//! Background worker: all database I/O runs as async tasks on the tokio
//! runtime, so the UI thread never blocks. The UI sends [`Request`]s and gets
//! a [`Response`] back as a message.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::config::{ConnId, ConnectionConfig};
use crate::db::{
    self, Cell, Connection, ForeignKey, PeekRow, ResultSet, RowEdit, RowKey, ServerInfo, TableInfo,
    TableProps, TableStructure,
};
use crate::secrets;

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
    Execute {
        conn: ConnId,
        tab: TabId,
        database: Option<String>,
        sql: String,
        max_rows: usize,
    },
    /// Loads table data; the driver builds the SELECT itself.
    SelectTable {
        conn: ConnId,
        tab: TabId,
        database: String,
        table: String,
        filter: String,
        order_by: String,
        limit: usize,
        /// Refuse a filter or order that makes the query write.
        read_only: bool,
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
    },
    RowFetched(TabId, Result<Vec<Cell>, String>),
    ForeignKeys(ConnId, String, Result<Vec<ForeignKey>, String>),
    Referenced(u64, Result<Option<PeekRow>, String>),
    EditDone {
        tab: TabId,
        edit: RowEdit,
        result: Result<u64, String>,
    },
}

type ConnMap = Arc<Mutex<HashMap<ConnId, Arc<dyn Connection>>>>;

/// How long closing a connection may take before we give up on it.
const CLOSE_TIMEOUT: Duration = Duration::from_secs(2);

/// Owns the open connections. [`Worker::run`] turns a [`Request`] into a
/// future that the UI runtime executes off the UI thread.
#[derive(Default)]
pub struct Worker {
    conns: ConnMap,
}

impl Worker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn run(&self, req: Request) -> impl Future<Output = Response> + Send + 'static {
        handle(req, self.conns.clone())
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
    mut cfg: ConnectionConfig,
    from_keychain: bool,
) -> Result<ConnectionConfig, String> {
    if from_keychain {
        let id = cfg.id;
        cfg.password = blocking(move || secrets::get(id))
            .await?
            .unwrap_or_default();
    }
    Ok(cfg)
}

fn err(e: anyhow::Error) -> String {
    format!("{e:#}")
}

fn get(conns: &ConnMap, id: ConnId) -> Result<Arc<dyn Connection>, String> {
    conns
        .lock()
        .unwrap()
        .get(&id)
        .cloned()
        .ok_or_else(|| "Not connected".to_string())
}

async fn handle(req: Request, conns: ConnMap) -> Response {
    match req {
        Request::Connect { cfg, from_keychain } => {
            let id = cfg.id;
            let cfg = match with_keychain_password(cfg, from_keychain).await {
                Ok(cfg) => cfg,
                Err(e) => return Response::NeedPassword(id, e),
            };
            let result = db::connect(&cfg).await.map_err(err).map(|c| {
                let info = c.server_info().clone();
                conns.lock().unwrap().insert(cfg.id, c);
                info
            });
            Response::Connected(cfg.id, result)
        }
        Request::Disconnect(id) => {
            let conn = conns.lock().unwrap().remove(&id);
            if let Some(conn) = conn {
                let _ = tokio::time::timeout(CLOSE_TIMEOUT, conn.close()).await;
            }
            Response::Disconnected(id)
        }
        Request::TestConnection { cfg, from_keychain } => {
            let cfg = match with_keychain_password(cfg, from_keychain).await {
                Ok(cfg) => cfg,
                Err(e) => {
                    return Response::TestResult(Err(format!("{e}; type the password to test")));
                }
            };
            let result = match db::connect(&cfg).await {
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
            let result = blocking(move || match password {
                Some(p) if !p.is_empty() => secrets::set(id, &p),
                _ => secrets::delete(id),
            })
            .await;
            Response::PasswordSaved(id, result)
        }
        Request::MigratePasswords(passwords) => {
            let results = blocking(move || {
                passwords
                    .into_iter()
                    .map(|(id, p)| (id, secrets::set(id, &p)))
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
        } => {
            let result = match get(&conns, conn) {
                Ok(c) => c
                    .execute(&sql, database.as_deref(), max_rows)
                    .await
                    .map_err(err),
                Err(e) => Err(e),
            };
            Response::QueryDone { tab, sql, result }
        }
        Request::SelectTable {
            conn,
            tab,
            database,
            table,
            filter,
            order_by,
            limit,
            read_only,
        } => {
            let (sql, result) = match get(&conns, conn) {
                Ok(c) => {
                    let sql = c.select_table_sql(&database, &table, &filter, &order_by, limit);
                    let result = match check_table_select(&sql, read_only) {
                        Ok(()) => c.execute(&sql, None, limit).await.map_err(err),
                        Err(e) => Err(e),
                    };
                    (sql, result)
                }
                Err(e) => (String::new(), Err(e)),
            };
            Response::QueryDone { tab, sql, result }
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

/// The data viewer pastes the filter and order into its `SELECT`. Refuse
/// anything that turns it into more than one statement (`1; DROP TABLE t`)
/// or, on a read-only connection, into a write (`1 INTO OUTFILE ...`).
fn check_table_select(sql: &str, read_only: bool) -> Result<(), String> {
    if crate::sql::split_statements(sql).len() != 1 {
        return Err(
            "The filter or order may not contain a ';' that starts another statement".into(),
        );
    }
    if read_only && crate::sql::is_write(sql) {
        return Err("Connection is read-only: the filter or order would write".into());
    }
    Ok(())
}
