//! Background worker: all database I/O runs as async tasks on the tokio
//! runtime, so the UI thread never blocks. The UI sends [`Request`]s and gets
//! a [`Response`] back as a message.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::config::{ConnId, ConnectionConfig};
use crate::db::{
    self, Cell, Connection, ResultSet, RowEdit, RowKey, ServerInfo, TableInfo, TableStructure,
};

pub type TabId = u64;

#[derive(Debug)]
pub enum Request {
    Connect(ConnectionConfig),
    Disconnect(ConnId),
    TestConnection(ConnectionConfig),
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
    },
    /// Loads one row, untruncated, for the row editor.
    FetchRow {
        conn: ConnId,
        tab: TabId,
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
    Disconnected(ConnId),
    TestResult(Result<ServerInfo, String>),
    Databases(ConnId, Result<Vec<String>, String>),
    Tables(ConnId, String, Result<Vec<TableInfo>, String>),
    Structure(TabId, Result<TableStructure, String>),
    QueryDone {
        tab: TabId,
        sql: String,
        result: Result<Vec<ResultSet>, String>,
    },
    RowFetched(TabId, Result<Vec<Cell>, String>),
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
        Request::Connect(cfg) => {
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
        Request::TestConnection(cfg) => {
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
        } => {
            let (sql, result) = match get(&conns, conn) {
                Ok(c) => {
                    let sql = c.select_table_sql(&database, &table, &filter, &order_by, limit);
                    let result = c.execute(&sql, None, limit).await.map_err(err);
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
        Request::ApplyEdit { conn, tab, edit } => {
            let result = match get(&conns, conn) {
                Ok(c) => c.apply_edit(&edit).await.map_err(err),
                Err(e) => Err(e),
            };
            Response::EditDone { tab, edit, result }
        }
    }
}
