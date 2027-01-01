//! The worker on a fake server. Here is what several files use.

mod connecting;
mod data;
mod edits;
mod exports;
mod panics;
mod queries;
mod runs;
mod sessions;
mod transactions;
mod updates;

use super::*;
use datadam_core::domain::export::{Format, Options};
use datadam_core::domain::failure::Failure;
use datadam_core::domain::{
    Blocked, Cell, ConnId, ConnectionConfig, ConnectionMode, Dialect, DriverKind, ForeignKey,
    Progress, Release, RowEdit, RowKey, Rows, Schema, ServerError, TableColumn, TableInfo,
    TableKind,
};
use datadam_core::error::OnlyOnce;
use datadam_core::ports::{Database, IN_TRANSACTION};
use datadam_core::testing::{
    FakeConnector, FakeDatabase, FakeInstaller, Held, HeldEnd, MemoryExports, MemorySecrets,
    cells_read, script,
};
use datadam_core::usecase::export_all::ExportJob;
use datadam_core::usecase::row_graph::{Answer, LookupError, RowGraph};
use datadam_core::usecase::stop::STOPPED;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::task::Poll;
use std::time::Instant;

/// The fakes, with an installer that can update.
fn ports() -> Ports {
    Ports {
        installer: Arc::new(FakeInstaller::default()),
        ..datadam_core::testing::ports()
    }
}

fn worker(db: &Arc<FakeDatabase>) -> (Worker, Arc<FakeConnector>, Arc<MemorySecrets>) {
    let connector = Arc::new(FakeConnector::to(db.clone()));
    let secrets = Arc::new(MemorySecrets::default());
    let worker = Worker::new(Ports {
        connector: connector.clone(),
        secrets: secrets.clone(),
        ..ports()
    });
    (worker, connector, secrets)
}

fn connect_with(cfg: &ConnectionConfig, from_keychain: bool, attempt: u64) -> Request {
    Request::Connect {
        cfg: cfg.clone(),
        from_keychain,
        attempt,
    }
}

static ATTEMPTS: AtomicU64 = AtomicU64::new(0);

fn next_attempt() -> u64 {
    ATTEMPTS.fetch_add(1, Ordering::SeqCst) + 1
}

/// Ends every attempt so far.
fn disconnect(conn: ConnId) -> Request {
    let up_to = ATTEMPTS.load(Ordering::SeqCst);
    Request::Disconnect { conn, up_to }
}

async fn connect(worker: &Worker, cfg: &ConnectionConfig) {
    let resp = worker.run(connect_with(cfg, false, next_attempt())).await;
    assert!(matches!(resp, Response::Connected(_, Ok(_))), "{resp:?}");
}

async fn connected() -> (Arc<FakeDatabase>, Worker, ConnectionConfig) {
    let db = Arc::new(FakeDatabase::default());
    let (worker, _, _) = worker(&db);
    let cfg = ConnectionConfig::new(DriverKind::MariaDb);
    connect(&worker, &cfg).await;
    (db, worker, cfg)
}

fn broken() -> HeldEnd {
    HeldEnd::Fails(DbError::Unreachable("broken pipe".into()))
}

fn all_rows(conn: ConnId, job: ExportJob, keep_session: bool) -> Request {
    Request::ExportAll {
        conn,
        tab: 1,
        job,
        copy: None,
        not_on_new: None,
        keep_session,
    }
}

fn has_session(worker: &Worker, tab: TabId) -> bool {
    worker.0.sessions.lock().unwrap().open.contains_key(&tab)
}

fn execute(conn: ConnId, tab: TabId, sql: &str, begin: bool) -> Request {
    Request::Execute {
        conn,
        tab,
        database: None,
        sql: script(Dialect::MySql, sql),
        max_rows: 10,
        begin,
        again: false,
        not_on_new: None,
        first: Arc::default(),
        after: None,
    }
}

fn executed(db: &FakeDatabase) -> Vec<String> {
    db.executed.lock().unwrap().clone()
}

/// What the worker made this of.
fn error_of(failure: &Failure) -> DbError {
    match &failure.only_once {
        Some(why) => DbError::OnlyOnce(why.clone()),
        None => DbError::Other(failure.said.to_string()),
    }
}

/// The error of a run, and whether the session was lost.
fn outcome(response: Response) -> (Option<DbError>, bool) {
    match response {
        Response::QueryDone {
            result,
            lost_session,
            ..
        } => (result.err().map(|f| error_of(&f)), lost_session),
        Response::Exported {
            result,
            lost_session,
            ..
        } => (result.err(), lost_session),
        other => panic!("another answer: {other:?}"),
    }
}

fn json(path: &str) -> ExportJob {
    ExportJob {
        sql: script(Dialect::MySql, "SELECT 1"),
        database: None,
        format: Format::Json,
        options: Options {
            header: true,
            null: "",
            table: String::new(),
            dialect: Dialect::MySql,
        },
        path: Some(path.into()),
        line_break: true,
        written: Arc::default(),
        stop: Arc::default(),
    }
}

fn select_table(conn: ConnId, filter: &str, mode: ConnectionMode) -> Request {
    Request::SelectTable {
        conn,
        tab: 1,
        database: "shop".into(),
        table: "orders".into(),
        filter: filter.into(),
        order_by: String::new(),
        limit: 10,
        mode,
    }
}

fn closed(db: &FakeDatabase) -> bool {
    db.closed.load(Ordering::SeqCst) > 0
}

const WRONG: &str = "Something went wrong in Datadam";

fn export_all_of(conn: ConnId) -> Request {
    let job = ExportJob {
        sql: script(Dialect::MySql, "SELECT 1"),
        database: None,
        format: Format::Csv,
        options: Options {
            header: true,
            null: "",
            table: String::new(),
            dialect: Dialect::MySql,
        },
        path: Some("t.csv".into()),
        line_break: true,
        written: Arc::default(),
        stop: Arc::default(),
    };
    Request::ExportAll {
        conn,
        tab: 1,
        job,
        copy: None,
        not_on_new: None,
        keep_session: true,
    }
}

/// Asks for more rows of a query and for all of them, on the session that
/// it ran on or not at all.
fn again(conn: ConnId, not_on_new: Option<&str>) -> [Request; 2] {
    let mut more = execute(conn, 1, "SELECT 1", false);
    if let Request::Execute {
        again,
        not_on_new: reason,
        ..
    } = &mut more
    {
        *again = true;
        *reason = not_on_new.map(Into::into);
    }
    let all = Request::ExportAll {
        conn,
        tab: 1,
        job: json("t.json"),
        copy: None,
        not_on_new: not_on_new.map(Into::into),
        keep_session: true,
    };
    [more, all]
}
