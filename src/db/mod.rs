//! Database abstraction layer.
//!
//! The UI only talks to the [`Connection`] trait. Every driver (MySQL and
//! MariaDB for now, later e.g. PostgreSQL or SQLite) provides an implementation.

pub mod mysql;

use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use async_trait::async_trait;

use crate::config::{ConnectionConfig, DriverKind};

/// One cell in a result set, already converted into something the UI can show.
#[derive(Clone, Debug)]
pub enum Cell {
    Null,
    Text(String),
    /// Non-UTF-8 data (BLOB etc.); we only keep a hex preview.
    Binary {
        len: usize,
        preview: String,
    },
}

impl Cell {
    /// Text as it goes to the clipboard.
    pub fn to_clipboard(&self) -> String {
        match self {
            Cell::Null => "NULL".into(),
            Cell::Text(s) => s.clone(),
            Cell::Binary { preview, .. } => preview.clone(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct ColumnMeta {
    pub name: String,
    pub type_name: String,
}

/// Result of a single statement.
#[derive(Clone, Debug, Default)]
pub struct ResultSet {
    pub columns: Vec<ColumnMeta>,
    pub rows: Vec<Vec<Cell>>,
    /// `true` if there were more rows than `max_rows`.
    pub truncated: bool,
    pub affected_rows: u64,
    pub last_insert_id: Option<u64>,
    pub elapsed: Duration,
}

impl ResultSet {
    pub fn has_rows(&self) -> bool {
        !self.columns.is_empty()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TableKind {
    Table,
    View,
    SystemView,
}

#[derive(Clone, Debug)]
pub struct TableInfo {
    pub name: String,
    pub kind: TableKind,
    pub engine: Option<String>,
    pub rows_estimate: Option<u64>,
    pub comment: String,
}

#[derive(Clone, Debug)]
pub struct ColumnInfo {
    pub name: String,
    pub column_type: String,
    pub nullable: bool,
    pub key: String,
    pub default: Option<String>,
    pub extra: String,
    pub comment: String,
}

#[derive(Clone, Debug)]
pub struct IndexInfo {
    pub name: String,
    pub unique: bool,
    pub columns: Vec<String>,
    pub index_type: String,
}

#[derive(Clone, Debug)]
pub struct TableStructure {
    pub columns: Vec<ColumnInfo>,
    pub indexes: Vec<IndexInfo>,
    pub ddl: String,
}

/// What the server reports about itself after connecting.
#[derive(Clone, Debug)]
pub struct ServerInfo {
    pub version: String,
    pub flavor: DriverKind,
}

impl ServerInfo {
    pub fn label(&self) -> String {
        format!("{} {}", self.flavor.label(), self.version)
    }
}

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

    async fn close(&self) -> Result<()>;
}

pub async fn connect(cfg: &ConnectionConfig) -> Result<Arc<dyn Connection>> {
    match cfg.driver {
        DriverKind::MySql | DriverKind::MariaDb => {
            Ok(Arc::new(mysql::MySqlConnection::connect(cfg).await?))
        }
    }
}
