//! The real servers for tests. Each run of a test program has databases of its
//! own, so that two runs on one server do not touch each other's: on PostgreSQL
//! all its schemas are in one database, and elsewhere its number is in the names,
//! see [`own`]. They go when the program ends, also after a failure. Those of a
//! program that was killed go with the first run a day later.
//!
//! Also used by the tests of the drivers.

// Each test file uses its own part of this.
#![allow(dead_code)]
#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "a test waits for its server"
)]

use std::sync::{Arc, LazyLock, Mutex, OnceLock};
use std::time::{Duration, SystemTime};

use datadam_core::domain::{ConnectionConfig, DriverKind};
use datadam_core::ports::{Connector, Database};

const PREFIX: &str = "datadam_";
const DAY: u64 = 24 * 60 * 60;

/// The time at which this program began and the number of its process.
static RUN: LazyLock<String> = LazyLock::new(|| format!("{:08x}{:06x}", now(), std::process::id()));

/// What to clean up in the end.
static USED: Mutex<Vec<(ConnectionConfig, Arc<dyn Connector>)>> = Mutex::new(Vec::new());

fn now() -> u64 {
    let since = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
    since.unwrap().as_secs()
}

/// The same text with the number of this run in each `datadam_…`, which is how
/// the name of every database of a test starts.
pub fn own(text: &str) -> &'static str {
    text.replace(PREFIX, &format!("{PREFIX}{}_", *RUN)).leak()
}

/// Says that a test does nothing. That is a failure with `DATADAM_TEST_NO_SKIP`,
/// as in CI, where it would look as if the test passed.
pub fn skip(why: &str) {
    let allowed = std::env::var_os("DATADAM_TEST_NO_SKIP").is_none();
    assert!(allowed, "{why}, and no test may be skipped");
    eprintln!("{why} — test skipped");
}

/// The server in the variables, or none when they are not there.
pub fn config(driver: DriverKind, connector: Arc<dyn Connector>) -> Option<ConnectionConfig> {
    let prefix = match driver {
        DriverKind::Postgres => "DATADAM_TEST_PG",
        _ => "DATADAM_TEST",
    };
    let var = |name: &str| std::env::var(format!("{prefix}_{name}")).ok();
    let Some(port) = var("PORT").and_then(|port| port.parse().ok()) else {
        skip(&format!("{prefix}_PORT not set"));
        return None;
    };
    let mut cfg = ConnectionConfig::new(driver);
    cfg.host = var("HOST").unwrap_or_else(|| "127.0.0.1".into());
    cfg.port = port;
    cfg.user = var("USER").unwrap_or_else(|| driver.default_user().into());
    cfg.password = var("PASSWORD").unwrap_or_default();
    cfg.database = var("DATABASE");
    cfg.save_password = false;

    static MYSQL: OnceLock<()> = OnceLock::new();
    static POSTGRES: OnceLock<()> = OnceLock::new();
    if driver == DriverKind::Postgres {
        POSTGRES.get_or_init(|| prepare(&cfg, connector, Some(own("datadam_run"))));
        cfg.database = Some(own("datadam_run").into());
    } else {
        MYSQL.get_or_init(|| prepare(&cfg, connector, None));
    }
    Some(cfg)
}

/// Once for each server, before its first test.
fn prepare(cfg: &ConnectionConfig, connector: Arc<dyn Connector>, create: Option<&'static str>) {
    unsafe extern "C" {
        fn atexit(then: extern "C" fn()) -> std::ffi::c_int;
    }
    static AT_EXIT: OnceLock<()> = OnceLock::new();
    // SAFETY: `clean_up` can be called at any time, and never unwinds.
    AT_EXIT.get_or_init(|| assert_eq!(unsafe { atexit(clean_up) }, 0));
    let server = (cfg.clone(), connector);
    USED.lock().unwrap().push(server.clone());
    wait(async move {
        let conn = connect(&server).await;
        remove(&conn, |_, began| began + DAY < now()).await;
        if let Some(name) = create {
            let sql = format!("CREATE DATABASE {name}");
            conn.execute(&sql, None, 1).await.expect("a database");
        }
    })
    .expect("a server that is ready");
}

/// The test program calls this when it is done, whether or not its tests passed.
extern "C" fn clean_up() {
    let used = USED.lock().map(|used| used.clone()).unwrap_or_default();
    let done = wait(async move {
        for server in used {
            let conn = connect(&server).await;
            let all = remove(&conn, |run, _| run == *RUN);
            let in_time = tokio::time::timeout(Duration::from_secs(20), all);
            in_time.await.expect("no databases that are in use");
        }
    });
    if done.is_err() {
        eprintln!("Not all databases of this run are gone: {PREFIX}{}_…", *RUN);
    }
}

async fn connect((cfg, connector): &(ConnectionConfig, Arc<dyn Connector>)) -> Arc<dyn Database> {
    connector.connect(cfg).await.expect("connect")
}

/// Removes the databases of the runs that `which` chooses, by their number and
/// the time at which they began.
async fn remove(conn: &Arc<dyn Database>, which: impl Fn(&str, u64) -> bool) {
    let (all, force) = match conn.server_info().flavor {
        DriverKind::Postgres => ("SELECT datname FROM pg_database", "WITH (FORCE)"),
        _ => ("SELECT schema_name FROM information_schema.schemata", ""),
    };
    let sets = conn.execute(all, None, 100_000).await.expect("databases");
    let rows = &sets[0].rows;
    for name in (0..rows.len()).filter_map(|row| rows.cell(row, 0)) {
        let name = name.to_clipboard();
        let Some((run, began)) = run_of(&name) else {
            continue;
        };
        if which(run, began) {
            let quoted = conn.server_info().flavor.dialect().quote_ident(&name);
            let sql = format!("DROP DATABASE IF EXISTS {quoted} {force}");
            conn.execute(&sql, None, 1).await.expect("a removal");
        }
    }
}

/// The run that a database is of, and when that began.
fn run_of(name: &str) -> Option<(&str, u64)> {
    let (run, _) = name.strip_prefix(PREFIX)?.split_once('_')?;
    let number = run.len() >= 14 && run.bytes().all(|b| b.is_ascii_hexdigit());
    let began = u64::from_str_radix(run.get(..8)?, 16).ok()?;
    number.then_some((run, began))
}

/// Waits on a thread of its own: a test already has a runtime on this one.
fn wait(future: impl Future<Output = ()> + Send + 'static) -> std::thread::Result<()> {
    let waits = std::thread::spawn(|| {
        let mut runtime = tokio::runtime::Builder::new_current_thread();
        runtime
            .enable_all()
            .build()
            .expect("a runtime")
            .block_on(future);
    });
    waits.join()
}
