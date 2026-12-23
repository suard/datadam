//! In-memory fakes of the ports, for tests. Nothing here talks to a server,
//! the keychain or the file system.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;

use crate::domain::{
    AppConfig, Cell, ConnId, ConnectionConfig, DriverKind, ForeignKey, PeekRow, ResultSet, RowEdit,
    RowKey, ServerInfo, TableInfo, TableProps, TableStructure,
};
use crate::error::{ConfigError, DbError, SecretError};
use crate::ports::{ConfigStore, Connector, Database, Ports, SecretStore, Session};

/// Fakes for every port: no saved connections, no saved passwords, and no
/// server to connect to.
pub fn ports() -> Ports {
    Ports {
        connector: Arc::new(FakeConnector::refusing()),
        secrets: Arc::new(MemorySecrets::default()),
        config: Arc::new(MemoryConfig::default()),
    }
}

/// Saved connections in memory.
#[derive(Default)]
pub struct MemoryConfig {
    pub saved: Mutex<AppConfig>,
}

impl ConfigStore for MemoryConfig {
    fn load(&self) -> AppConfig {
        self.saved.lock().unwrap().clone()
    }

    fn save(&self, cfg: &AppConfig) -> Result<(), ConfigError> {
        *self.saved.lock().unwrap() = cfg.clone();
        Ok(())
    }

    fn location(&self) -> Option<String> {
        None
    }
}

/// Saved passwords in memory.
#[derive(Default)]
pub struct MemorySecrets {
    pub passwords: Mutex<HashMap<ConnId, String>>,
}

impl SecretStore for MemorySecrets {
    fn get(&self, id: ConnId) -> Result<Option<String>, SecretError> {
        Ok(self.passwords.lock().unwrap().get(&id).cloned())
    }

    fn set(&self, id: ConnId, password: &str) -> Result<(), SecretError> {
        self.passwords.lock().unwrap().insert(id, password.into());
        Ok(())
    }

    fn delete(&self, id: ConnId) -> Result<(), SecretError> {
        self.passwords.lock().unwrap().remove(&id);
        Ok(())
    }
}

/// Hands out a [`FakeDatabase`], or refuses every connection.
pub struct FakeConnector {
    database: Option<Arc<FakeDatabase>>,
    /// The config of each connect, password included.
    pub connects: Mutex<Vec<ConnectionConfig>>,
}

impl FakeConnector {
    pub fn refusing() -> Self {
        Self {
            database: None,
            connects: Mutex::default(),
        }
    }

    pub fn to(database: Arc<FakeDatabase>) -> Self {
        Self {
            database: Some(database),
            connects: Mutex::default(),
        }
    }
}

#[async_trait]
impl Connector for FakeConnector {
    async fn connect(&self, cfg: &ConnectionConfig) -> Result<Arc<dyn Database>, DbError> {
        self.connects.lock().unwrap().push(cfg.clone());
        match &self.database {
            Some(db) => Ok(db.clone()),
            None => Err(DbError::Unreachable("No server in tests".into())),
        }
    }
}

/// A database that answers every query with `result` and remembers the SQL
/// it was sent, through sessions too (which also log `START TRANSACTION`,
/// `COMMIT`, `ROLLBACK` and `CLOSE`).
pub struct FakeDatabase {
    info: ServerInfo,
    pub result: ResultSet,
    pub executed: Arc<Mutex<Vec<String>>>,
    /// Sessions opened so far.
    pub sessions: Arc<Mutex<usize>>,
    /// When set, the next statement a session executes fails with it.
    pub session_error: Arc<Mutex<Option<DbError>>>,
}

impl Default for FakeDatabase {
    fn default() -> Self {
        Self {
            info: ServerInfo {
                version: "11.4.5-MariaDB".into(),
                flavor: DriverKind::MariaDb,
            },
            result: ResultSet::default(),
            executed: Arc::default(),
            sessions: Arc::default(),
            session_error: Arc::default(),
        }
    }
}

#[async_trait]
impl Database for FakeDatabase {
    fn server_info(&self) -> &ServerInfo {
        &self.info
    }

    async fn list_databases(&self) -> Result<Vec<String>, DbError> {
        Ok(Vec::new())
    }

    async fn list_tables(&self, _database: &str) -> Result<Vec<TableInfo>, DbError> {
        Ok(Vec::new())
    }

    async fn table_structure(
        &self,
        _database: &str,
        _table: &str,
    ) -> Result<TableStructure, DbError> {
        Ok(TableStructure {
            columns: Vec::new(),
            indexes: Vec::new(),
            ddl: String::new(),
        })
    }

    async fn execute(
        &self,
        sql: &str,
        _database: Option<&str>,
        _max_rows: usize,
    ) -> Result<Vec<ResultSet>, DbError> {
        self.executed.lock().unwrap().push(sql.into());
        Ok(vec![self.result.clone()])
    }

    fn select_table_sql(
        &self,
        database: &str,
        table: &str,
        filter: &str,
        order_by: &str,
        limit: usize,
    ) -> String {
        let mut sql = format!("SELECT * FROM {database}.{table}");
        if !filter.trim().is_empty() {
            sql += &format!(" WHERE {filter}");
        }
        if !order_by.trim().is_empty() {
            sql += &format!(" ORDER BY {order_by}");
        }
        sql + &format!(" LIMIT {limit}")
    }

    async fn fetch_row(
        &self,
        _database: &str,
        _table: &str,
        _key: &RowKey,
    ) -> Result<Vec<Cell>, DbError> {
        Err(DbError::NotFound("No rows in tests".into()))
    }

    async fn apply_edit(&self, _edit: &RowEdit) -> Result<u64, DbError> {
        Ok(1)
    }

    async fn table_properties(&self, _database: &str, _table: &str) -> Result<TableProps, DbError> {
        Ok(TableProps::default())
    }

    async fn count_rows(&self, _database: &str, _table: &str) -> Result<u64, DbError> {
        Ok(self.result.rows.len() as u64)
    }

    async fn foreign_keys(&self, _database: &str) -> Result<Vec<ForeignKey>, DbError> {
        Ok(Vec::new())
    }

    async fn fetch_referenced(
        &self,
        _database: &str,
        _table: &str,
        _key: &RowKey,
    ) -> Result<Option<PeekRow>, DbError> {
        Ok(None)
    }

    async fn close(&self) -> Result<(), DbError> {
        Ok(())
    }

    async fn open_session(&self) -> Result<Arc<dyn Session>, DbError> {
        *self.sessions.lock().unwrap() += 1;
        Ok(Arc::new(FakeSession {
            result: self.result.clone(),
            executed: self.executed.clone(),
            error: self.session_error.clone(),
        }))
    }
}

/// A session of a [`FakeDatabase`].
struct FakeSession {
    result: ResultSet,
    executed: Arc<Mutex<Vec<String>>>,
    error: Arc<Mutex<Option<DbError>>>,
}

impl FakeSession {
    fn log(&self, sql: &str) -> Result<(), DbError> {
        if let Some(e) = self.error.lock().unwrap().take() {
            return Err(e);
        }
        self.executed.lock().unwrap().push(sql.into());
        Ok(())
    }
}

#[async_trait]
impl Session for FakeSession {
    async fn execute(
        &self,
        sql: &str,
        _database: Option<&str>,
        _max_rows: usize,
    ) -> Result<Vec<ResultSet>, DbError> {
        self.log(sql)?;
        Ok(vec![self.result.clone()])
    }

    async fn begin(&self) -> Result<(), DbError> {
        self.log("START TRANSACTION")
    }

    async fn commit(&self) -> Result<(), DbError> {
        self.log("COMMIT")
    }

    async fn rollback(&self) -> Result<(), DbError> {
        self.log("ROLLBACK")
    }

    async fn close(&self) -> Result<(), DbError> {
        self.log("CLOSE")
    }
}
