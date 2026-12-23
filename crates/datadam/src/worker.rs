//! Background worker: all database I/O runs as async tasks on the tokio
//! runtime, so the UI thread never blocks. The UI sends [`Request`]s and gets
//! a [`Response`] back as a message.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use datadam_core::domain::{
    Cell, ForeignKey, PeekRow, ResultSet, RowEdit, RowKey, ServerInfo, TableInfo, TableProps,
    TableStructure,
};
use datadam_core::domain::{ConnId, ConnectionConfig, ConnectionMode};
use datadam_core::error::DbError;
use datadam_core::ports::{Connector, Database, SecretStore, Session};
use datadam_core::usecase::run::check_table_select;

pub type TabId = u64;

#[derive(Debug)]
pub enum Request {
    /// Connects; with `from_keychain` the password is read from the keychain first.
    Connect {
        cfg: ConnectionConfig,
        from_keychain: bool,
    },
    Disconnect(ConnId),
    TestConnection {
        cfg: ConnectionConfig,
        from_keychain: bool,
    },
    /// Stores (`Some`) or removes (`None`) a connection's password in the keychain.
    SavePassword(ConnId, Option<String>),
    /// Moves plain-text passwords from an old config into the keychain.
    MigratePasswords(Vec<(ConnId, String)>),
    ListDatabases(ConnId),
    ListTables {
        conn: ConnId,
        database: String,
    },
    LoadStructure {
        conn: ConnId,
        tab: TabId,
        database: String,
        table: String,
    },
    TableProps {
        conn: ConnId,
        tab: TabId,
        database: String,
        table: String,
    },
    CountRows {
        conn: ConnId,
        tab: TabId,
        database: String,
        table: String,
    },
    /// Runs SQL from a SQL tab on that tab's own session (opened on first
    /// use); with `begin` a transaction is started first.
    Execute {
        conn: ConnId,
        tab: TabId,
        database: Option<String>,
        sql: String,
        max_rows: usize,
        begin: bool,
    },
    /// Commits (`commit`) or rolls back the transaction of a tab's session.
    EndTransaction {
        tab: TabId,
        commit: bool,
    },
    /// Closes a tab's session, rolling back what is open.
    CloseSession(TabId),
    /// Loads table data; the driver builds the SELECT itself.
    SelectTable {
        conn: ConnId,
        tab: TabId,
        database: String,
        table: String,
        filter: String,
        order_by: String,
        limit: usize,
        /// A read-only connection refuses a filter or order that writes.
        mode: ConnectionMode,
    },
    /// Loads one row, untruncated, for the row editor.
    FetchRow {
        conn: ConnId,
        tab: TabId,
        database: String,
        table: String,
        key: RowKey,
    },
    /// Loads the foreign keys of a database.
    ForeignKeys {
        conn: ConnId,
        database: String,
    },
    /// Loads the row a foreign key value refers to (`peek` identifies the request).
    FetchReferenced {
        conn: ConnId,
        peek: u64,
        database: String,
        table: String,
        key: RowKey,
    },
    /// Saves a row edit from the row editor.
    ApplyEdit {
        conn: ConnId,
        tab: TabId,
        edit: RowEdit,
    },
}

#[derive(Debug, Clone)]
pub enum Response {
    Connected(ConnId, Result<ServerInfo, String>),
    /// The keychain could not provide the password: the app has to ask for it.
    NeedPassword(ConnId, String),
    PasswordSaved(ConnId, Result<(), String>),
    PasswordsMigrated(Vec<(ConnId, Result<(), String>)>),
    Disconnected(ConnId),
    TestResult(Result<ServerInfo, String>),
    Databases(ConnId, Result<Vec<String>, String>),
    Tables(ConnId, String, Result<Vec<TableInfo>, String>),
    Structure(TabId, Result<TableStructure, String>),
    TableProps(TabId, Result<Box<TableProps>, String>),
    RowCount(TabId, Result<u64, String>),
    QueryDone {
        tab: TabId,
        sql: String,
        result: Result<Vec<ResultSet>, String>,
        /// The tab's session dropped (and with it any open transaction); the
        /// next run opens a new one.
        lost_session: bool,
    },
    TransactionEnded {
        tab: TabId,
        commit: bool,
        result: Result<(), String>,
    },
    SessionClosed(TabId),
    RowFetched(TabId, Result<Vec<Cell>, String>),
    ForeignKeys(ConnId, String, Result<Vec<ForeignKey>, String>),
    Referenced(u64, Result<Option<PeekRow>, String>),
    EditDone {
        tab: TabId,
        edit: RowEdit,
        result: Result<u64, String>,
    },
}

type ConnMap = Arc<Mutex<HashMap<ConnId, Arc<dyn Database>>>>;
/// The session of each SQL tab, with the connection it belongs to.
type SessionMap = Arc<Mutex<HashMap<TabId, (ConnId, Arc<dyn Session>)>>>;

/// How long closing a connection may take before we give up on it.
const CLOSE_TIMEOUT: Duration = Duration::from_secs(2);

/// Owns the open connections. [`Worker::run`] turns a [`Request`] into a
/// future that the UI runtime executes off the UI thread.
pub struct Worker {
    conns: ConnMap,
    sessions: SessionMap,
    connector: Arc<dyn Connector>,
    secrets: Arc<dyn SecretStore>,
}

/// What a request runs with.
#[derive(Clone)]
struct Env {
    conns: ConnMap,
    sessions: SessionMap,
    connector: Arc<dyn Connector>,
    secrets: Arc<dyn SecretStore>,
}

impl Worker {
    pub fn new(connector: Arc<dyn Connector>, secrets: Arc<dyn SecretStore>) -> Self {
        Self {
            conns: ConnMap::default(),
            sessions: SessionMap::default(),
            connector,
            secrets,
        }
    }

    pub fn run(&self, req: Request) -> impl Future<Output = Response> + Send + 'static {
        handle(
            req,
            Env {
                conns: self.conns.clone(),
                sessions: self.sessions.clone(),
                connector: self.connector.clone(),
                secrets: self.secrets.clone(),
            },
        )
    }
}

/// Runs a blocking keychain call off the async runtime's threads.
async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    tokio::task::spawn_blocking(f)
        .await
        .expect("keychain task panicked")
}

/// Fills in the password from the keychain; no saved password means none.
async fn with_keychain_password(
    secrets: &Arc<dyn SecretStore>,
    mut cfg: ConnectionConfig,
    from_keychain: bool,
) -> Result<ConnectionConfig, String> {
    if from_keychain {
        let id = cfg.id;
        let secrets = secrets.clone();
        cfg.password = blocking(move || secrets.get(id))
            .await
            .map_err(|e| e.to_string())?
            .unwrap_or_default();
    }
    Ok(cfg)
}

fn err(e: DbError) -> String {
    e.to_string()
}

fn get(conns: &ConnMap, id: ConnId) -> Result<Arc<dyn Database>, String> {
    conns
        .lock()
        .unwrap()
        .get(&id)
        .cloned()
        .ok_or_else(|| "Not connected".to_string())
}

/// The tab's session on `conn`, opened if it has none (or one on another
/// connection, which is closed first).
async fn session(
    conns: &ConnMap,
    sessions: &SessionMap,
    conn: ConnId,
    tab: TabId,
) -> Result<Arc<dyn Session>, DbError> {
    let existing = sessions.lock().unwrap().get(&tab).cloned();
    match existing {
        Some((c, s)) if c == conn => return Ok(s),
        Some((_, old)) => {
            sessions.lock().unwrap().remove(&tab);
            let _ = tokio::time::timeout(CLOSE_TIMEOUT, old.close()).await;
        }
        None => {}
    }
    let db = get(conns, conn).map_err(DbError::Unreachable)?;
    let s = db.open_session().await?;
    sessions.lock().unwrap().insert(tab, (conn, s.clone()));
    Ok(s)
}

/// Closes and forgets the sessions `which` picks.
async fn close_sessions(sessions: &SessionMap, which: impl Fn(TabId, ConnId) -> bool) {
    let closing: Vec<Arc<dyn Session>> = {
        let mut map = sessions.lock().unwrap();
        let tabs: Vec<TabId> = map
            .iter()
            .filter(|(t, (c, _))| which(**t, *c))
            .map(|(t, _)| *t)
            .collect();
        tabs.iter()
            .filter_map(|t| map.remove(t))
            .map(|(_, s)| s)
            .collect()
    };
    for s in closing {
        let _ = tokio::time::timeout(CLOSE_TIMEOUT, s.close()).await;
    }
}

async fn handle(req: Request, env: Env) -> Response {
    let Env {
        conns,
        sessions,
        connector,
        secrets,
    } = env;
    match req {
        Request::Connect { cfg, from_keychain } => {
            let id = cfg.id;
            let cfg = match with_keychain_password(&secrets, cfg, from_keychain).await {
                Ok(cfg) => cfg,
                Err(e) => return Response::NeedPassword(id, e),
            };
            let result = connector.connect(&cfg).await.map_err(err).map(|c| {
                let info = c.server_info().clone();
                conns.lock().unwrap().insert(cfg.id, c);
                info
            });
            Response::Connected(cfg.id, result)
        }
        Request::Disconnect(id) => {
            close_sessions(&sessions, |_, c| c == id).await;
            let conn = conns.lock().unwrap().remove(&id);
            if let Some(conn) = conn {
                let _ = tokio::time::timeout(CLOSE_TIMEOUT, conn.close()).await;
            }
            Response::Disconnected(id)
        }
        Request::TestConnection { cfg, from_keychain } => {
            let cfg = match with_keychain_password(&secrets, cfg, from_keychain).await {
                Ok(cfg) => cfg,
                Err(e) => {
                    return Response::TestResult(Err(format!("{e}; type the password to test")));
                }
            };
            let result = match connector.connect(&cfg).await {
                Ok(c) => {
                    let info = c.server_info().clone();
                    let _ = tokio::time::timeout(CLOSE_TIMEOUT, c.close()).await;
                    Ok(info)
                }
                Err(e) => Err(err(e)),
            };
            Response::TestResult(result)
        }
        Request::SavePassword(id, password) => {
            let result = blocking(move || {
                match password {
                    Some(p) if !p.is_empty() => secrets.set(id, &p),
                    _ => secrets.delete(id),
                }
                .map_err(|e| e.to_string())
            })
            .await;
            Response::PasswordSaved(id, result)
        }
        Request::MigratePasswords(passwords) => {
            let results = blocking(move || {
                passwords
                    .into_iter()
                    .map(|(id, p)| (id, secrets.set(id, &p).map_err(|e| e.to_string())))
                    .collect()
            })
            .await;
            Response::PasswordsMigrated(results)
        }
        Request::ListDatabases(id) => {
            let result = match get(&conns, id) {
                Ok(c) => c.list_databases().await.map_err(err),
                Err(e) => Err(e),
            };
            Response::Databases(id, result)
        }
        Request::ListTables { conn, database } => {
            let result = match get(&conns, conn) {
                Ok(c) => c.list_tables(&database).await.map_err(err),
                Err(e) => Err(e),
            };
            Response::Tables(conn, database, result)
        }
        Request::LoadStructure {
            conn,
            tab,
            database,
            table,
        } => {
            let result = match get(&conns, conn) {
                Ok(c) => c.table_structure(&database, &table).await.map_err(err),
                Err(e) => Err(e),
            };
            Response::Structure(tab, result)
        }
        Request::TableProps {
            conn,
            tab,
            database,
            table,
        } => {
            let result = match get(&conns, conn) {
                Ok(c) => c
                    .table_properties(&database, &table)
                    .await
                    .map(Box::new)
                    .map_err(err),
                Err(e) => Err(e),
            };
            Response::TableProps(tab, result)
        }
        Request::CountRows {
            conn,
            tab,
            database,
            table,
        } => {
            let result = match get(&conns, conn) {
                Ok(c) => c.count_rows(&database, &table).await.map_err(err),
                Err(e) => Err(e),
            };
            Response::RowCount(tab, result)
        }
        Request::Execute {
            conn,
            tab,
            database,
            sql,
            max_rows,
            begin,
        } => {
            let result = async {
                let s = session(&conns, &sessions, conn, tab).await?;
                if begin {
                    s.begin().await?;
                }
                s.execute(&sql, database.as_deref(), max_rows).await
            }
            .await;
            let lost_session = matches!(result, Err(DbError::Unreachable(_)));
            if lost_session {
                close_sessions(&sessions, |t, _| t == tab).await;
            }
            Response::QueryDone {
                tab,
                sql,
                result: result.map_err(err),
                lost_session,
            }
        }
        Request::EndTransaction { tab, commit } => {
            let s = sessions.lock().unwrap().get(&tab).map(|(_, s)| s.clone());
            let result = match s {
                Some(s) if commit => s.commit().await.map_err(err),
                Some(s) => s.rollback().await.map_err(err),
                None => Err("No open transaction: the tab has no session".to_string()),
            };
            Response::TransactionEnded {
                tab,
                commit,
                result,
            }
        }
        Request::CloseSession(tab) => {
            close_sessions(&sessions, |t, _| t == tab).await;
            Response::SessionClosed(tab)
        }
        Request::SelectTable {
            conn,
            tab,
            database,
            table,
            filter,
            order_by,
            limit,
            mode,
        } => {
            let (sql, result) = match get(&conns, conn) {
                Ok(c) => {
                    let sql = c.select_table_sql(&database, &table, &filter, &order_by, limit);
                    let result = match check_table_select(&sql, mode) {
                        Ok(()) => c.execute(&sql, None, limit).await.map_err(err),
                        Err(e) => Err(e),
                    };
                    (sql, result)
                }
                Err(e) => (String::new(), Err(e)),
            };
            Response::QueryDone {
                tab,
                sql,
                result,
                lost_session: false,
            }
        }
        Request::FetchRow {
            conn,
            tab,
            database,
            table,
            key,
        } => {
            let result = match get(&conns, conn) {
                Ok(c) => c.fetch_row(&database, &table, &key).await.map_err(err),
                Err(e) => Err(e),
            };
            Response::RowFetched(tab, result)
        }
        Request::ForeignKeys { conn, database } => {
            let result = match get(&conns, conn) {
                Ok(c) => c.foreign_keys(&database).await.map_err(err),
                Err(e) => Err(e),
            };
            Response::ForeignKeys(conn, database, result)
        }
        Request::FetchReferenced {
            conn,
            peek,
            database,
            table,
            key,
        } => {
            let result = match get(&conns, conn) {
                Ok(c) => c
                    .fetch_referenced(&database, &table, &key)
                    .await
                    .map_err(err),
                Err(e) => Err(e),
            };
            Response::Referenced(peek, result)
        }
        Request::ApplyEdit { conn, tab, edit } => {
            let result = match get(&conns, conn) {
                Ok(c) => c.apply_edit(&edit).await.map_err(err),
                Err(e) => Err(e),
            };
            Response::EditDone { tab, edit, result }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use datadam_core::domain::DriverKind;
    use datadam_core::testing::{FakeConnector, FakeDatabase, MemorySecrets};

    fn worker(db: &Arc<FakeDatabase>) -> (Worker, Arc<FakeConnector>, Arc<MemorySecrets>) {
        let connector = Arc::new(FakeConnector::to(db.clone()));
        let secrets = Arc::new(MemorySecrets::default());
        let worker = Worker::new(connector.clone(), secrets.clone());
        (worker, connector, secrets)
    }

    async fn connect(worker: &Worker, cfg: &ConnectionConfig) {
        let resp = worker
            .run(Request::Connect {
                cfg: cfg.clone(),
                from_keychain: true,
            })
            .await;
        assert!(matches!(resp, Response::Connected(_, Ok(_))), "{resp:?}");
    }

    #[tokio::test]
    async fn connect_takes_the_password_from_the_keychain() {
        let db = Arc::new(FakeDatabase::default());
        let (worker, connector, secrets) = worker(&db);
        let cfg = ConnectionConfig::new(DriverKind::MariaDb);
        secrets.set(cfg.id, "from keychain").unwrap();
        connect(&worker, &cfg).await;
        assert_eq!(
            connector.connects.lock().unwrap()[0].password,
            "from keychain"
        );
    }

    #[tokio::test]
    async fn requests_before_connecting_fail() {
        let db = Arc::new(FakeDatabase::default());
        let (worker, _, _) = worker(&db);
        let resp = worker.run(Request::ListDatabases(1)).await;
        assert!(matches!(resp, Response::Databases(1, Err(e)) if e == "Not connected"));
    }

    #[tokio::test]
    async fn table_filter_that_starts_a_statement_is_not_sent() {
        let db = Arc::new(FakeDatabase::default());
        let (worker, _, _) = worker(&db);
        let cfg = ConnectionConfig::new(DriverKind::MariaDb);
        connect(&worker, &cfg).await;
        let select = |filter: &str| Request::SelectTable {
            conn: cfg.id,
            tab: 1,
            database: "shop".into(),
            table: "orders".into(),
            filter: filter.into(),
            order_by: String::new(),
            limit: 10,
            mode: ConnectionMode::Normal,
        };
        let resp = worker.run(select("1; DROP TABLE orders")).await;
        assert!(matches!(resp, Response::QueryDone { result: Err(_), .. }));
        assert!(db.executed.lock().unwrap().is_empty());

        let resp = worker.run(select("id = 1")).await;
        assert!(matches!(resp, Response::QueryDone { result: Ok(_), .. }));
        assert_eq!(
            *db.executed.lock().unwrap(),
            ["SELECT * FROM shop.orders WHERE id = 1 LIMIT 10"]
        );
    }

    #[tokio::test]
    async fn saving_an_empty_password_removes_it() {
        let db = Arc::new(FakeDatabase::default());
        let (worker, _, secrets) = worker(&db);
        secrets.set(7, "old").unwrap();
        worker
            .run(Request::SavePassword(7, Some(String::new())))
            .await;
        assert_eq!(secrets.get(7).unwrap(), None);
    }

    fn execute(conn: ConnId, tab: TabId, sql: &str, begin: bool) -> Request {
        Request::Execute {
            conn,
            tab,
            database: None,
            sql: sql.into(),
            max_rows: 10,
            begin,
        }
    }

    fn executed(db: &FakeDatabase) -> Vec<String> {
        db.executed.lock().unwrap().clone()
    }

    #[tokio::test]
    async fn a_tab_keeps_its_session_between_runs() {
        let db = Arc::new(FakeDatabase::default());
        let (worker, _, _) = worker(&db);
        let cfg = ConnectionConfig::new(DriverKind::MariaDb);
        connect(&worker, &cfg).await;
        worker.run(execute(cfg.id, 1, "SELECT 1", false)).await;
        worker.run(execute(cfg.id, 1, "SELECT 2", false)).await;
        assert_eq!(*db.sessions.lock().unwrap(), 1);
        worker.run(execute(cfg.id, 2, "SELECT 3", false)).await;
        assert_eq!(*db.sessions.lock().unwrap(), 2);
        assert_eq!(executed(&db), ["SELECT 1", "SELECT 2", "SELECT 3"]);
    }

    #[tokio::test]
    async fn begin_starts_a_transaction_before_the_sql() {
        let db = Arc::new(FakeDatabase::default());
        let (worker, _, _) = worker(&db);
        let cfg = ConnectionConfig::new(DriverKind::MariaDb);
        connect(&worker, &cfg).await;
        let resp = worker
            .run(execute(cfg.id, 1, "DELETE FROM t WHERE id = 1", true))
            .await;
        assert!(matches!(
            resp,
            Response::QueryDone {
                result: Ok(_),
                lost_session: false,
                ..
            }
        ));
        assert_eq!(
            executed(&db),
            ["START TRANSACTION", "DELETE FROM t WHERE id = 1"]
        );
    }

    #[tokio::test]
    async fn commit_and_rollback_end_the_tab_transaction() {
        let db = Arc::new(FakeDatabase::default());
        let (worker, _, _) = worker(&db);
        let cfg = ConnectionConfig::new(DriverKind::MariaDb);
        connect(&worker, &cfg).await;
        worker
            .run(execute(cfg.id, 1, "DELETE FROM t WHERE id = 1", true))
            .await;
        let resp = worker
            .run(Request::EndTransaction {
                tab: 1,
                commit: true,
            })
            .await;
        assert!(matches!(
            resp,
            Response::TransactionEnded {
                tab: 1,
                commit: true,
                result: Ok(())
            }
        ));
        worker
            .run(Request::EndTransaction {
                tab: 1,
                commit: false,
            })
            .await;
        assert_eq!(executed(&db)[2..], ["COMMIT", "ROLLBACK"]);
    }

    #[tokio::test]
    async fn ending_a_transaction_without_a_session_fails() {
        let db = Arc::new(FakeDatabase::default());
        let (worker, _, _) = worker(&db);
        let resp = worker
            .run(Request::EndTransaction {
                tab: 9,
                commit: true,
            })
            .await;
        assert!(matches!(
            resp,
            Response::TransactionEnded { result: Err(_), .. }
        ));
    }

    #[tokio::test]
    async fn closing_a_session_rolls_back_and_frees_it() {
        let db = Arc::new(FakeDatabase::default());
        let (worker, _, _) = worker(&db);
        let cfg = ConnectionConfig::new(DriverKind::MariaDb);
        connect(&worker, &cfg).await;
        worker.run(execute(cfg.id, 1, "SELECT 1", false)).await;
        worker.run(Request::CloseSession(1)).await;
        assert_eq!(executed(&db).last().unwrap(), "CLOSE");
        worker.run(execute(cfg.id, 1, "SELECT 2", false)).await;
        assert_eq!(*db.sessions.lock().unwrap(), 2);
    }

    #[tokio::test]
    async fn disconnecting_closes_the_sessions_of_that_connection() {
        let db = Arc::new(FakeDatabase::default());
        let (worker, _, _) = worker(&db);
        let cfg = ConnectionConfig::new(DriverKind::MariaDb);
        connect(&worker, &cfg).await;
        worker.run(execute(cfg.id, 1, "SELECT 1", false)).await;
        worker.run(Request::Disconnect(cfg.id)).await;
        assert_eq!(executed(&db).last().unwrap(), "CLOSE");
    }

    #[tokio::test]
    async fn a_lost_session_is_reported_and_replaced() {
        let db = Arc::new(FakeDatabase::default());
        let (worker, _, _) = worker(&db);
        let cfg = ConnectionConfig::new(DriverKind::MariaDb);
        connect(&worker, &cfg).await;
        worker.run(execute(cfg.id, 1, "SELECT 1", false)).await;
        *db.session_error.lock().unwrap() = Some(DbError::Unreachable("gone".into()));
        let resp = worker.run(execute(cfg.id, 1, "SELECT 2", false)).await;
        assert!(matches!(
            resp,
            Response::QueryDone {
                result: Err(_),
                lost_session: true,
                ..
            }
        ));
        worker.run(execute(cfg.id, 1, "SELECT 3", false)).await;
        assert_eq!(*db.sessions.lock().unwrap(), 2);
    }
}
