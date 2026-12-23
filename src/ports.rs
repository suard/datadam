//! Ports: the traits the use cases and the app need from the outside world.
//! They take and return domain types, never driver or UI types. Adapters
//! implement them; `main.rs` picks the adapters and hands them over.

use std::sync::Arc;

use anyhow::Result;
use async_trait::async_trait;

use crate::domain::{
    AppConfig, Cell, ConnId, ConnectionConfig, ForeignKey, PeekRow, ResultSet, RowEdit, RowKey,
    ServerInfo, TableInfo, TableProps, TableStructure,
};

/// An open connection to a database server.
#[async_trait]
pub trait Database: Send + Sync {
    fn server_info(&self) -> &ServerInfo;

    async fn list_databases(&self) -> Result<Vec<String>>;
    async fn list_tables(&self, database: &str) -> Result<Vec<TableInfo>>;
    async fn table_structure(&self, database: &str, table: &str) -> Result<TableStructure>;

    /// Executes one or more (`;`-separated) statements.
    /// `database`, if given, is set as the default schema first.
    async fn execute(
        &self,
        sql: &str,
        database: Option<&str>,
        max_rows: usize,
    ) -> Result<Vec<ResultSet>>;

    /// Builds a SELECT for a table's data viewer.
    fn select_table_sql(
        &self,
        database: &str,
        table: &str,
        filter: &str,
        order_by: &str,
        limit: usize,
    ) -> String;

    /// Loads one row by its primary key, without truncating long values.
    /// Fails when no row or more than one row matches.
    async fn fetch_row(&self, database: &str, table: &str, key: &RowKey) -> Result<Vec<Cell>>;

    /// Runs one row edit and returns the number of affected rows. An UPDATE
    /// or DELETE whose row no longer exists is an error.
    async fn apply_edit(&self, edit: &RowEdit) -> Result<u64>;

    /// Properties of one table or view (sizes, engine, dates, …).
    async fn table_properties(&self, database: &str, table: &str) -> Result<TableProps>;

    /// The exact number of rows (`SELECT COUNT(*)`); slow on big tables.
    async fn count_rows(&self, database: &str, table: &str) -> Result<u64>;

    /// All foreign keys declared in a database.
    async fn foreign_keys(&self, database: &str) -> Result<Vec<ForeignKey>>;

    /// The row `key` refers to, with its columns; `None` when no row matches.
    /// Long values are cut like in the result grid.
    async fn fetch_referenced(
        &self,
        database: &str,
        table: &str,
        key: &RowKey,
    ) -> Result<Option<PeekRow>>;

    async fn close(&self) -> Result<()>;
}

/// Opens a [`Database`] for a saved connection.
#[async_trait]
pub trait Connector: Send + Sync {
    async fn connect(&self, cfg: &ConnectionConfig) -> Result<Arc<dyn Database>>;
}

/// Where saved passwords live. Calls may block (and show an OS prompt), so
/// they are made off the UI thread.
pub trait SecretStore: Send + Sync {
    /// The saved password, or `None` when there is none.
    fn get(&self, id: ConnId) -> Result<Option<String>, String>;
    fn set(&self, id: ConnId, password: &str) -> Result<(), String>;
    /// Removes the saved password; a missing one is fine.
    fn delete(&self, id: ConnId) -> Result<(), String>;
}

/// Where the saved connections live.
pub trait ConfigStore: Send + Sync {
    /// The saved connections; an empty config when there are none or they
    /// can't be read.
    fn load(&self) -> AppConfig;
    fn save(&self, cfg: &AppConfig) -> Result<()>;
    /// Where they are kept, for the log.
    fn location(&self) -> Option<String>;
}

/// The adapters the app runs with.
#[derive(Clone)]
pub struct Ports {
    pub connector: Arc<dyn Connector>,
    pub secrets: Arc<dyn SecretStore>,
    pub config: Arc<dyn ConfigStore>,
}
