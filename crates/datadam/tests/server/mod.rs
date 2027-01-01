//! The real servers for tests. Each run of a test program has databases of its
//! own, so that two runs on one server do not touch each other's: on PostgreSQL
//! all its schemas are in one database, and elsewhere its number is in the names,
//! see [`own`].
//!
//! The server can also hold databases that somebody needs. So a test only removes
//! what [`create`] made in this very run, by its exact name: at the end of the test,
//! or when the program ends after a failure. What a killed program leaves stays
//! there; CONTRIBUTING.md says how to see it.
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

use datadam_core::domain::{ConnectionConfig, ConnectionMode, DriverKind};
use datadam_core::ports::{Connector, Database};

const PREFIX: &str = "datadam_";

/// The time at which this program began and the number of its process.
static RUN: LazyLock<String> = LazyLock::new(|| {
    let since = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
    format!("{:08x}{:06x}", since.unwrap().as_secs(), std::process::id())
});

/// How to reach a kind of server.
static CONNECTORS: Mutex<Vec<(DriverKind, Arc<dyn Connector>)>> = Mutex::new(Vec::new());

/// The databases that this program made and did not remove yet, each with the
/// server it is on.
static MADE: Mutex<Vec<(ConnectionConfig, String)>> = Mutex::new(Vec::new());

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

    let mut connectors = CONNECTORS.lock().unwrap();
    if !connectors.iter().any(|(known, _)| *known == driver) {
        connectors.push((driver, connector));
    }
    drop(connectors);

    if driver == DriverKind::Postgres {
        static DATABASE: OnceLock<&str> = OnceLock::new();
        let name = DATABASE.get_or_init(|| {
            let (cfg, name) = (cfg.clone(), own("datadam_run"));
            wait(async move { create(&cfg, &[name]).await }).expect("a database for this run");
            name
        });
        cfg.database = Some((*name).into());
    }
    Some(cfg)
}

/// Makes these databases, whose names come from [`own`]. Fails when there is one
/// already: that is of somebody else.
pub async fn create(cfg: &ConnectionConfig, names: &[&str]) {
    // SAFETY: as in `stdlib.h`, of macOS and of Linux.
    unsafe extern "C" {
        fn atexit(then: extern "C" fn()) -> std::ffi::c_int;
    }
    static AT_EXIT: OnceLock<()> = OnceLock::new();
    // SAFETY: `clean_up` takes nothing and is there until the program ends. A
    // panic does not leave it: in `extern "C"` that ends the program.
    AT_EXIT.get_or_init(|| assert_eq!(unsafe { atexit(clean_up) }, 0));

    let conn = connect(cfg).await;
    for name in names {
        assert!(name.starts_with(own(PREFIX)), "{name} is not of this run");
        let made = conn.execute(&on(cfg, "CREATE", name), None, 1).await;
        made.unwrap_or_else(|e| panic!("{name} can't be made: {e}"));
        // Only now it is ours.
        MADE.lock().unwrap().push((cfg.clone(), name.to_string()));
    }
}

/// Removes databases that [`create`] made on this server, and no others.
pub async fn remove(cfg: &ConnectionConfig, names: &[&str]) {
    for name in names {
        // Not in one line with the panic, which would spoil the list for all.
        let found = MADE
            .lock()
            .unwrap()
            .iter()
            .find(|made| is(made, cfg, name))
            .cloned();
        let (made, _) = found.unwrap_or_else(|| panic!("this run did not make {name}"));
        let sql = on(&made, "DROP", name);
        let removed = connect(&made).await.execute(&sql, None, 1).await;
        removed.unwrap_or_else(|e| panic!("{name} can't be removed: {e}"));
        forget(cfg, name);
    }
}

/// For a test that removed a database itself: it is not of this run any more.
pub fn forget(cfg: &ConnectionConfig, name: &str) {
    MADE.lock().unwrap().retain(|made| !is(made, cfg, name));
}

/// Whether this is the database with that name on that server.
fn is((at, made): &(ConnectionConfig, String), cfg: &ConnectionConfig, name: &str) -> bool {
    (at.driver, &at.host, at.port) == (cfg.driver, &cfg.host, cfg.port) && made == name
}

/// For a test of each driver: a database that is there already is not taken over,
/// and not removed either.
pub async fn leaves_what_is_there(cfg: ConnectionConfig) {
    let name = own("datadam_there");
    let conn = connect(&cfg).await;
    conn.execute(&on(&cfg, "CREATE", name), None, 1)
        .await
        .unwrap();
    for removes in [false, true] {
        let cfg = cfg.clone();
        let does = tokio::spawn(async move {
            match removes {
                true => remove(&cfg, &[name]).await,
                false => create(&cfg, &[name]).await,
            }
        });
        does.await.expect_err("a test that stops");
    }
    // That works only when it is still there. This test did make it.
    conn.execute(&on(&cfg, "DROP", name), None, 1)
        .await
        .unwrap();
}

fn on(cfg: &ConnectionConfig, does: &str, name: &str) -> String {
    let force = match (cfg.driver, does) {
        (DriverKind::Postgres, "DROP") => " WITH (FORCE)",
        _ => "",
    };
    let name = cfg.driver.dialect().quote_ident(name);
    format!("{does} DATABASE {name}{force}")
}

/// The test program calls this when it is done, whether or not its tests passed.
extern "C" fn clean_up() {
    let Ok(left) = MADE.lock().map(|made| made.clone()) else {
        return;
    };
    for (cfg, name) in left {
        let this = name.clone();
        let done = wait(async move {
            let names = [this.as_str()];
            let in_time = tokio::time::timeout(Duration::from_secs(20), remove(&cfg, &names));
            in_time.await.expect("a database that is not in use");
        });
        if done.is_err() {
            eprintln!("This database of the tests is still there: {name}");
        }
    }
}

/// A connection that may write, whatever the test is about.
async fn connect(cfg: &ConnectionConfig) -> Arc<dyn Database> {
    let connector = {
        let connectors = CONNECTORS.lock().unwrap();
        let known = connectors.iter().find(|(driver, _)| *driver == cfg.driver);
        known.expect("a server from `config`").1.clone()
    };
    let mut cfg = cfg.clone();
    cfg.mode = ConnectionMode::Normal;
    connector.connect(&cfg).await.expect("connect")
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
