//! Database abstraction layer.
//!
//! The UI only talks to the [`Connection`] trait. Every driver (MySQL and
//! MariaDB for now, later e.g. PostgreSQL or SQLite) provides an implementation.
//! The data it returns lives in [`crate::domain`].

pub mod mysql;

use std::sync::Arc;

use anyhow::Result;
use async_trait::async_trait;

use crate::config::{ConnectionConfig, DriverKind};
pub use crate::domain::edit::{EditValue, RowEdit, RowKey};
pub use crate::domain::model::*;

#[async_trait]
pub trait Connection: Send + Sync {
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

pub async fn connect(cfg: &ConnectionConfig) -> Result<Arc<dyn Connection>> {
    match cfg.driver {
        DriverKind::MySql | DriverKind::MariaDb => {
            Ok(Arc::new(mysql::MySqlConnection::connect(cfg).await?))
        }
    }
}
