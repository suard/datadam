//! Database abstraction layer.
//!
//! The UI only talks to the [`Connection`] trait. Every driver (MySQL and
//! MariaDB for now, later e.g. PostgreSQL or SQLite) provides an implementation.

pub mod edit;
pub mod mysql;

use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use async_trait::async_trait;

use crate::config::{ConnectionConfig, DriverKind};
pub use edit::{EditValue, RowEdit, RowKey};

/// One row read on its own: its columns and values.
pub type PeekRow = (Vec<ColumnMeta>, Vec<Cell>);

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
    /// Order for sorting a result column: NULL first (as in MySQL), then numbers
    /// by value, then other text case-insensitively, then binary data by length.
    /// Grouping by kind first keeps the order total for mixed columns.
    pub fn sort_cmp(&self, other: &Cell) -> std::cmp::Ordering {
        self.sort_key().cmp_key(&other.sort_key())
    }

    fn sort_key(&self) -> SortKey<'_> {
        match self {
            Cell::Null => SortKey::Null,
            Cell::Text(s) => match s.trim().parse::<f64>() {
                Ok(n) if !n.is_nan() => SortKey::Number(n),
                _ => SortKey::Text(s),
            },
            Cell::Binary { len, .. } => SortKey::Binary(*len),
        }
    }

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
    /// The table column this result column comes straight from; `None` for
    /// expressions.
    pub origin: Option<ColumnOrigin>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ColumnOrigin {
    pub database: String,
    pub table: String,
    pub column: String,
}

/// A declared foreign key: `table.columns` refer to `ref_table.ref_columns`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForeignKey {
    pub name: String,
    pub table: String,
    pub columns: Vec<String>,
    pub ref_database: String,
    pub ref_table: String,
    pub ref_columns: Vec<String>,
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

/// Properties of a table from `information_schema.TABLES`. `None` where the
/// server has no value (views have no sizes or engine).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TableProps {
    pub kind: TableKind,
    pub engine: Option<String>,
    pub row_format: Option<String>,
    /// An estimate for InnoDB.
    pub rows_estimate: Option<u64>,
    pub avg_row_length: Option<u64>,
    pub data_length: Option<u64>,
    pub index_length: Option<u64>,
    pub auto_increment: Option<u64>,
    pub collation: Option<String>,
    /// `YYYY-MM-DD HH:MM:SS`.
    pub created: Option<String>,
    pub updated: Option<String>,
    pub comment: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum TableKind {
    #[default]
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
    /// `MariaDB 11.4.5`: MariaDB puts its name in the version too
    /// (`11.4.5-MariaDB`); it is shown once.
    pub fn label(&self) -> String {
        let flavor = self.flavor.label();
        let version = match self.version.split_once(&format!("-{flavor}")) {
            Some((number, rest)) => format!("{number}{rest}"),
            None => self.version.clone(),
        };
        format!("{flavor} {version}")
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

enum SortKey<'a> {
    Null,
    Number(f64),
    Text(&'a str),
    Binary(usize),
}

impl SortKey<'_> {
    fn rank(&self) -> u8 {
        match self {
            SortKey::Null => 0,
            SortKey::Number(_) => 1,
            SortKey::Text(_) => 2,
            SortKey::Binary(_) => 3,
        }
    }

    fn cmp_key(&self, other: &Self) -> std::cmp::Ordering {
        match (self, other) {
            (SortKey::Number(a), SortKey::Number(b)) => a.total_cmp(b),
            (SortKey::Text(a), SortKey::Text(b)) => a
                .to_lowercase()
                .cmp(&b.to_lowercase())
                .then_with(|| a.cmp(b)),
            (SortKey::Binary(a), SortKey::Binary(b)) => a.cmp(b),
            _ => self.rank().cmp(&other.rank()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Cell;

    fn text(s: &str) -> Cell {
        Cell::Text(s.into())
    }

    #[test]
    fn sort_cmp_orders_nulls_numbers_and_text() {
        let mut cells = [
            text("10"),
            Cell::Null,
            text("9"),
            text("-2.5"),
            text("b"),
            text("A"),
            text("1a"),
        ];
        cells.sort_by(Cell::sort_cmp);
        let shown: Vec<String> = cells.iter().map(Cell::to_clipboard).collect();
        assert_eq!(shown, ["NULL", "-2.5", "9", "10", "1a", "A", "b"]);
    }

    #[test]
    fn server_label_names_the_flavor_once() {
        let info = |version: &str, flavor| super::ServerInfo {
            version: version.into(),
            flavor,
        };
        assert_eq!(
            info("11.4.5-MariaDB", crate::config::DriverKind::MariaDb).label(),
            "MariaDB 11.4.5"
        );
        assert_eq!(
            info(
                "10.11.6-MariaDB-0+deb12u1",
                crate::config::DriverKind::MariaDb
            )
            .label(),
            "MariaDB 10.11.6-0+deb12u1"
        );
        assert_eq!(
            info("8.0.36", crate::config::DriverKind::MySql).label(),
            "MySQL 8.0.36"
        );
    }
}
