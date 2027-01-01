//! MySQL and MariaDB driver based on `mysql_async`.
//!
//! Both servers speak the same wire protocol, so one implementation is enough.
//! After connecting we use `VERSION()` to detect which flavor it really is.

// Here and not in `Cargo.toml`: the tests share a file that has unsafe code.
#![forbid(unsafe_code)]

mod relations;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use async_trait::async_trait;
use mysql_async::consts::{ColumnType, StatusFlags};
use mysql_async::prelude::*;
use mysql_async::{
    Column, Conn, Opts, OptsBuilder, Params, Pool, PoolConstraints, PoolOpts, Row, SslOpts, Value,
};

use datadam_core::domain::limit::limit_rows;
use datadam_core::domain::{
    Cell, ColumnInfo, ColumnMeta, ColumnOrigin, ConnectionConfig, ConnectionMode, Dialect,
    DriverKind, EditValue, FirstRows, ForeignKey, IndexInfo, PeekRow, ReferringRows, ResultSet,
    RowEdit, RowKey, ServerError, ServerInfo, TableColumn, TableInfo, TableKind, TableProps,
    TableRelations, TableStructure,
};
use datadam_core::error::{DbError, OnlyOnce};
use datadam_core::ports::{Connector, Database, IN_TRANSACTION, PART, RowSink, Session};

/// A row of `information_schema.TABLES`: name, type, engine, rows, comment.
type TableRow = (String, String, Option<String>, Option<u64>, Option<String>);

/// Both servers share one dialect.
const SQL: Dialect = Dialect::MySql;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// The answer about a session's database is only shown, so a run never waits
/// long for it.
const DATABASE_TIMEOUT: Duration = Duration::from_secs(2);
/// Which server this is: behind a proxy two connections can be on two.
const SERVER: &str = "CONCAT_WS('/', @@hostname, @@port, @@server_id)";
const BINARY_CHARSET: u16 = 63;
const MAX_CELL_CHARS: usize = 10_000;

/// Opens MySQL and MariaDB connections.
pub struct MySqlConnector;

#[async_trait]
impl Connector for MySqlConnector {
    async fn connect(&self, cfg: &ConnectionConfig) -> Result<Arc<dyn Database>, DbError> {
        match cfg.driver {
            DriverKind::MySql | DriverKind::MariaDb => match MySqlConnection::connect(cfg).await {
                Ok(c) => Ok(Arc::new(c)),
                // Whatever else stops a connection, the server is out of reach.
                Err(e) => Err(match db_error(e) {
                    DbError::Query(e) => DbError::Unreachable(e.to_string()),
                    DbError::Other(m) => DbError::Unreachable(m),
                    e => e,
                }),
            },
            DriverKind::Postgres => Err(DbError::Other(
                "The MySQL adapter cannot open a PostgreSQL connection".into(),
            )),
        }
    }
}

pub struct MySqlConnection {
    pool: Pool,
    /// For sessions, which open a connection of their own with the same
    /// settings (read-only mode included), and compressed if the user allows it.
    opts: Opts,
    info: ServerInfo,
}

/// How the driver connects with the settings of `cfg`.
fn options(cfg: &ConnectionConfig) -> Opts {
    let mut builder = OptsBuilder::default()
        .ip_or_hostname(cfg.host.clone())
        .tcp_port(cfg.port)
        .user(Some(cfg.user.clone()))
        .pass(Some(cfg.password.clone()).filter(|p| !p.is_empty()))
        .db_name(cfg.database.clone().filter(|d| !d.is_empty()))
        // On by default: it then goes on with whatever server has a socket on
        // this computer at the path that the one in the settings names.
        .prefer_socket(false)
        .pool_opts(
            PoolOpts::default()
                .with_constraints(PoolConstraints::new(0, 8).expect("valid pool limits")),
        );
    if cfg.mode == ConnectionMode::ReadOnly {
        // Run on every new pooled connection and again after each reset,
        // so the server refuses writes the SQL check might have missed.
        builder = builder.setup(vec!["SET SESSION TRANSACTION READ ONLY"]);
    }
    if cfg.use_tls {
        builder = builder.ssl_opts(Some(
            SslOpts::default().with_danger_accept_invalid_certs(cfg.tls_accept_invalid_certs),
        ));
    }
    Opts::from(builder)
}

/// The same for a session. Only those compress: SQL tabs and exports can have many
/// rows, and for the little that goes over the pool it is not worth the work.
fn session_options(cfg: &ConnectionConfig, opts: &Opts) -> Opts {
    if !cfg.compress {
        return opts.clone();
    }
    // The level is for what Datadam sends, which is little. The server has its own.
    let level = mysql_async::Compression::fast();
    OptsBuilder::from_opts(opts.clone())
        .compression(level)
        .into()
}

impl MySqlConnection {
    pub async fn connect(cfg: &ConnectionConfig) -> Result<Self> {
        let opts = options(cfg);
        let pool = Pool::new(opts.clone());
        let version: String = tokio::time::timeout(CONNECT_TIMEOUT, async {
            let mut conn = pool.get_conn().await?;
            let v: Option<String> = conn.query_first("SELECT VERSION()").await?;
            Ok::<_, mysql_async::Error>(v.unwrap_or_default())
        })
        .await
        .map_err(|_| {
            anyhow!(
                "Timed out after {}s while connecting",
                CONNECT_TIMEOUT.as_secs()
            )
        })?
        .context("Connecting failed")?;

        let flavor = if version.to_ascii_lowercase().contains("mariadb") {
            DriverKind::MariaDb
        } else {
            DriverKind::MySql
        };

        Ok(Self {
            pool,
            opts: session_options(cfg, &opts),
            info: ServerInfo { version, flavor },
        })
    }
}

// The driver work, with `anyhow` errors; the port below converts them.
impl MySqlConnection {
    async fn list_databases_raw(&self) -> Result<Vec<String>> {
        let mut conn = self.pool.get_conn().await?;
        Ok(conn.query("SHOW DATABASES").await?)
    }

    async fn list_tables_raw(&self, database: &str) -> Result<Vec<TableInfo>> {
        let mut conn = self.pool.get_conn().await?;
        let rows: Vec<TableRow> = conn
            .exec(
                "SELECT TABLE_NAME, TABLE_TYPE, ENGINE, TABLE_ROWS, TABLE_COMMENT \
                 FROM information_schema.TABLES WHERE TABLE_SCHEMA = ? ORDER BY TABLE_NAME",
                (database,),
            )
            .await?;

        Ok(rows
            .into_iter()
            .map(|(name, ty, engine, rows, comment)| TableInfo {
                name,
                kind: match ty.as_str() {
                    "VIEW" => TableKind::View,
                    "SYSTEM VIEW" => TableKind::SystemView,
                    _ => TableKind::Table,
                },
                engine,
                rows_estimate: rows,
                comment: comment.unwrap_or_default(),
            })
            .collect())
    }

    async fn table_properties_raw(&self, database: &str, table: &str) -> Result<TableProps> {
        let mut conn = self.pool.get_conn().await?;
        // MySQL 8 caches these statistics for a day by default; MariaDB has
        // no such cache (nor the variable).
        if self.info.flavor == DriverKind::MySql {
            conn.query_drop("SET SESSION information_schema_stats_expiry = 0")
                .await?;
        }
        let row: Option<Row> = conn
            .exec_first(
                "SELECT TABLE_TYPE, ENGINE, ROW_FORMAT, TABLE_ROWS, AVG_ROW_LENGTH, \
                 DATA_LENGTH, INDEX_LENGTH, AUTO_INCREMENT, TABLE_COLLATION, \
                 CREATE_TIME, UPDATE_TIME, TABLE_COMMENT \
                 FROM information_schema.TABLES WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ?",
                (database, table),
            )
            .await?;
        let Some(mut row) = row else {
            return Err(not_found(format!("Table {database}.{table} not found")));
        };
        let mut text = |i: usize| -> Option<String> {
            match row.take::<Value, _>(i)? {
                Value::NULL => None,
                Value::Bytes(b) => Some(String::from_utf8_lossy(&b).into_owned()),
                Value::Date(y, mo, d, h, mi, s, _) => {
                    Some(format!("{y:04}-{mo:02}-{d:02} {h:02}:{mi:02}:{s:02}"))
                }
                Value::Int(n) => Some(n.to_string()),
                Value::UInt(n) => Some(n.to_string()),
                other => Some(other.as_sql(true)),
            }
        };
        let kind = match text(0).as_deref() {
            Some("VIEW") => TableKind::View,
            Some("SYSTEM VIEW") => TableKind::SystemView,
            _ => TableKind::Table,
        };
        let engine = text(1);
        let row_format = text(2);
        let mut number = |i: usize| text(i).and_then(|t| t.parse::<u64>().ok());
        let rows_estimate = number(3);
        let avg_row_length = number(4);
        let data_length = number(5);
        let index_length = number(6);
        let auto_increment = number(7);
        Ok(TableProps {
            kind,
            engine,
            row_format,
            rows_estimate,
            avg_row_length,
            data_length,
            index_length,
            auto_increment,
            collation: text(8),
            created: text(9),
            updated: text(10),
            comment: text(11).unwrap_or_default(),
        })
    }

    async fn count_rows_raw(&self, database: &str, table: &str) -> Result<u64> {
        let mut conn = self.pool.get_conn().await?;
        let count: Option<u64> = conn
            .query_first(format!(
                "SELECT COUNT(*) FROM {}",
                SQL.table_ref(database, table)
            ))
            .await?;
        Ok(count.unwrap_or(0))
    }

    async fn table_structure_raw(&self, database: &str, table: &str) -> Result<TableStructure> {
        let mut conn = self.pool.get_conn().await?;

        type ColRow = (
            String,
            String,
            String,
            String,
            Option<String>,
            String,
            String,
        );
        let cols: Vec<ColRow> = conn
            .exec(
                "SELECT COLUMN_NAME, COLUMN_TYPE, IS_NULLABLE, COLUMN_KEY, COLUMN_DEFAULT, EXTRA, \
                 COLUMN_COMMENT FROM information_schema.COLUMNS \
                 WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ? ORDER BY ORDINAL_POSITION",
                (database, table),
            )
            .await?;
        let columns = cols
            .into_iter()
            .map(
                |(name, column_type, nullable, key, default, extra, comment)| ColumnInfo {
                    name,
                    column_type,
                    nullable: nullable == "YES",
                    key,
                    // MariaDB returns a NULL default as the text 'NULL'.
                    default: default
                        .filter(|d| !(self.info.flavor == DriverKind::MariaDb && d == "NULL")),
                    extra,
                    comment,
                },
            )
            .collect();

        let idx_rows: Vec<(String, i64, Option<String>, String)> = conn
            .exec(
                "SELECT INDEX_NAME, NON_UNIQUE, COLUMN_NAME, INDEX_TYPE \
                 FROM information_schema.STATISTICS \
                 WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ? ORDER BY INDEX_NAME, SEQ_IN_INDEX",
                (database, table),
            )
            .await?;
        let mut indexes: Vec<IndexInfo> = Vec::new();
        for (name, non_unique, column, index_type) in idx_rows {
            // Functional indexes (MySQL 8) have no column name.
            let column = column.unwrap_or_else(|| "(expression)".into());
            match indexes.last_mut() {
                Some(last) if last.name == name => last.columns.push(column),
                _ => indexes.push(IndexInfo {
                    primary: name == "PRIMARY",
                    name,
                    unique: non_unique == 0,
                    columns: vec![column],
                    index_type,
                }),
            }
        }

        // SHOW CREATE TABLE works for views too; the DDL is always in column 2.
        let ddl_row: Option<Row> = conn
            .query_first(format!(
                "SHOW CREATE TABLE {}.{}",
                SQL.quote_ident(database),
                SQL.quote_ident(table)
            ))
            .await?;
        let ddl = ddl_row
            .and_then(|r| r.get_opt::<String, _>(1).and_then(|v| v.ok()))
            .unwrap_or_default();

        Ok(TableStructure {
            columns,
            indexes,
            ddl,
        })
    }

    async fn execute_raw(
        &self,
        sql: &str,
        database: Option<&str>,
        max_rows: usize,
    ) -> Result<Vec<ResultSet>, DbError> {
        let conn = self.pool.get_conn().await;
        let mut conn = conn.map_err(|e| db_error(e.into()))?;
        let (server, first) = (self.info.flavor, FirstRows::default());
        run_sql(&mut conn, server, sql, database, max_rows, &first).await
    }

    async fn fetch_row_raw(&self, database: &str, table: &str, key: &RowKey) -> Result<Vec<Cell>> {
        let (cond, params) = key_condition(key);
        let sql = format!(
            "SELECT * FROM {} WHERE {cond} LIMIT 2",
            SQL.table_ref(database, table)
        );
        let mut conn = self.pool.get_conn().await?;
        let rows: Vec<Row> = conn.exec(sql, params).await?;
        match rows.len() {
            0 => {
                return Err(not_found(format!(
                    "Row {} not found; it may have been deleted",
                    key.label()
                )));
            }
            1 => {}
            _ => bail!("More than one row matches {}", key.label()),
        }
        let row = rows.into_iter().next().expect("one row");
        let columns = row.columns();
        Ok(convert_row(row, &columns, false))
    }

    async fn foreign_keys_raw(&self, database: &str) -> Result<Vec<ForeignKey>> {
        let mut conn = self.pool.get_conn().await?;
        let rows: Vec<(String, String, String, String, String, String)> = conn
            .exec(
                "SELECT CONSTRAINT_NAME, TABLE_NAME, COLUMN_NAME, REFERENCED_TABLE_SCHEMA, \
                        REFERENCED_TABLE_NAME, REFERENCED_COLUMN_NAME \
                 FROM information_schema.KEY_COLUMN_USAGE \
                 WHERE TABLE_SCHEMA = ? AND REFERENCED_TABLE_NAME IS NOT NULL \
                 ORDER BY TABLE_NAME, CONSTRAINT_NAME, ORDINAL_POSITION",
                (database,),
            )
            .await?;
        let mut keys: Vec<ForeignKey> = Vec::new();
        for (name, table, column, ref_db, ref_table, ref_column) in rows {
            match keys.last_mut() {
                Some(k) if k.name == name && k.table == table => {
                    k.columns.push(column);
                    k.ref_columns.push(ref_column);
                }
                _ => keys.push(ForeignKey {
                    name,
                    table,
                    columns: vec![column],
                    ref_database: ref_db,
                    ref_table,
                    ref_columns: vec![ref_column],
                }),
            }
        }
        Ok(keys)
    }

    async fn columns_raw(&self, database: &str) -> Result<Vec<TableColumn>> {
        let mut conn = self.pool.get_conn().await?;
        let rows: Vec<(String, String, String, String, String, String)> = conn
            .exec(
                "SELECT TABLE_NAME, COLUMN_NAME, COLUMN_TYPE, IS_NULLABLE, COLUMN_KEY, \
                        COLUMN_COMMENT \
                 FROM information_schema.COLUMNS WHERE TABLE_SCHEMA = ? \
                 ORDER BY TABLE_NAME, ORDINAL_POSITION",
                (database,),
            )
            .await?;
        Ok(rows
            .into_iter()
            .map(
                |(table, name, column_type, nullable, key, comment)| TableColumn {
                    table,
                    name,
                    column_type,
                    nullable: nullable == "YES",
                    primary: key == "PRI",
                    comment,
                },
            )
            .collect())
    }

    async fn apply_edit_raw(&self, edit: &RowEdit) -> Result<u64> {
        if let RowEdit::Update { set, .. } = edit
            && set.is_empty()
        {
            bail!("Nothing to update");
        }
        let (sql, params) = SQL.edit_sql(edit);
        let mut conn = self.pool.get_conn().await?;
        conn.exec_drop(
            sql,
            Params::Positional(params.iter().map(to_value).collect()),
        )
        .await?;
        let affected = conn.affected_rows();
        if affected > 0 {
            return Ok(affected);
        }
        match edit {
            // MySQL counts only rows that really changed, so an UPDATE writing
            // the same values reports 0. Check the row is still there.
            RowEdit::Update {
                database,
                table,
                key,
                ..
            } => {
                let (cond, params) = key_condition(key);
                let sql = format!(
                    "SELECT 1 FROM {} WHERE {cond} LIMIT 1",
                    SQL.table_ref(database, table)
                );
                let found: Option<u8> = conn.exec_first(sql, params).await?;
                if found.is_none() {
                    return Err(not_found(format!(
                        "Row {} not found; it may have been deleted or its key changed",
                        key.label()
                    )));
                }
                Ok(0)
            }
            RowEdit::Delete { key, .. } => Err(not_found(format!(
                "Row {} not found; it may have been deleted or its key changed",
                key.label()
            ))),
            RowEdit::Insert { .. } => Ok(0),
        }
    }

    async fn close_raw(&self) -> Result<()> {
        self.pool.clone().disconnect().await?;
        Ok(())
    }
}

#[async_trait]
impl Database for MySqlConnection {
    fn server_info(&self) -> &ServerInfo {
        &self.info
    }

    async fn list_databases(&self) -> Result<Vec<String>, DbError> {
        self.list_databases_raw().await.map_err(db_error)
    }

    async fn list_tables(&self, database: &str) -> Result<Vec<TableInfo>, DbError> {
        self.list_tables_raw(database).await.map_err(db_error)
    }

    async fn table_structure(
        &self,
        database: &str,
        table: &str,
    ) -> Result<TableStructure, DbError> {
        self.table_structure_raw(database, table)
            .await
            .map_err(db_error)
    }

    async fn execute(
        &self,
        sql: &str,
        database: Option<&str>,
        max_rows: usize,
    ) -> Result<Vec<ResultSet>, DbError> {
        self.execute_raw(sql, database, max_rows).await
    }

    fn select_table_sql(
        &self,
        database: &str,
        table: &str,
        filter: &str,
        order_by: &str,
        limit: usize,
    ) -> String {
        SQL.select_table(database, table, filter, order_by, limit)
    }

    async fn fetch_row(
        &self,
        database: &str,
        table: &str,
        key: &RowKey,
    ) -> Result<Vec<Cell>, DbError> {
        self.fetch_row_raw(database, table, key)
            .await
            .map_err(db_error)
    }

    async fn apply_edit(&self, edit: &RowEdit) -> Result<u64, DbError> {
        self.apply_edit_raw(edit).await.map_err(db_error)
    }

    async fn table_properties(&self, database: &str, table: &str) -> Result<TableProps, DbError> {
        self.table_properties_raw(database, table)
            .await
            .map_err(db_error)
    }

    async fn count_rows(&self, database: &str, table: &str) -> Result<u64, DbError> {
        self.count_rows_raw(database, table).await.map_err(db_error)
    }

    async fn foreign_keys(&self, database: &str) -> Result<Vec<ForeignKey>, DbError> {
        self.foreign_keys_raw(database).await.map_err(db_error)
    }

    async fn columns(&self, database: &str) -> Result<Vec<TableColumn>, DbError> {
        self.columns_raw(database).await.map_err(db_error)
    }

    async fn fetch_referenced(
        &self,
        database: &str,
        table: &str,
        key: &RowKey,
        time_limit: Option<Duration>,
    ) -> Result<Option<PeekRow>, DbError> {
        self.fetch_referenced_limited(database, table, key, time_limit)
            .await
    }

    async fn table_relations(
        &self,
        database: &str,
        table: &str,
        time_limit: Duration,
    ) -> Result<TableRelations, DbError> {
        self.table_relations_limited(database, table, time_limit)
            .await
    }

    async fn fetch_referring(
        &self,
        database: &str,
        table: &str,
        key: &RowKey,
        limit: usize,
        time_limit: Duration,
    ) -> Result<ReferringRows, DbError> {
        self.fetch_referring_limited(database, table, key, limit, time_limit)
            .await
    }

    async fn close(&self) -> Result<(), DbError> {
        self.close_raw().await.map_err(db_error)
    }

    async fn open_session(&self) -> Result<Arc<dyn Session>, DbError> {
        let open = async {
            let mut conn = Conn::new(self.opts.clone()).await?;
            // Now, before there is anything that a query could disturb. It is
            // only for the bar: a server that does not answer it can still run
            // SQL.
            let asked = format!("SELECT CONNECTION_ID(), {SERVER}");
            let answer = conn.query_first::<Row, _>(asked);
            let on_server = match tokio::time::timeout(DATABASE_TIMEOUT, answer).await {
                Ok(Ok(row)) => row.and_then(|row| mysql_async::from_row_opt(row).ok()),
                Ok(Err(mysql_async::Error::Server(_))) => None,
                Ok(Err(e)) => return Err(e),
                // An answer that comes later would be taken for that of the
                // user's SQL.
                Err(_) => {
                    conn = Conn::new(self.opts.clone()).await?;
                    None
                }
            };
            Ok::<_, mysql_async::Error>((conn, on_server))
        };
        let (conn, on_server) = tokio::time::timeout(CONNECT_TIMEOUT, open)
            .await
            .map_err(|_| {
                DbError::Unreachable(format!(
                    "No answer from the server within {} s",
                    CONNECT_TIMEOUT.as_secs()
                ))
            })?
            .map_err(|e| db_error(e.into()))?;
        Ok(Arc::new(MySqlSession {
            conn: tokio::sync::Mutex::new(Some(conn)),
            in_use: AtomicBool::new(false),
            opts: self.opts.clone(),
            pool: self.pool.clone(),
            on_server,
            server: self.info.flavor,
        }))
    }
}

/// Something a statement expected is not there.
#[derive(Debug)]
struct NotFound(String);

impl std::fmt::Display for NotFound {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for NotFound {}

fn not_found(message: String) -> anyhow::Error {
    NotFound(message).into()
}

/// MySQL error codes for a refused user name or password.
const ACCESS_DENIED: [u16; 3] = [1044, 1045, 1698];

/// Converts a driver error at the port: the message is what the server said,
/// the kind says what went wrong.
fn db_error(e: anyhow::Error) -> DbError {
    let message = message(&e);
    if e.chain().any(|c| c.is::<NotFound>()) {
        return DbError::NotFound(message);
    }
    match e
        .chain()
        .find_map(|c| c.downcast_ref::<mysql_async::Error>())
    {
        Some(mysql_async::Error::Server(s)) if ACCESS_DENIED.contains(&s.code) => {
            DbError::AccessDenied(message)
        }
        Some(mysql_async::Error::Server(s)) => DbError::Query(ServerError {
            message,
            code: Some(s.code.to_string()),
            ..ServerError::default()
        }),
        Some(mysql_async::Error::Io(_))
        | Some(mysql_async::Error::Driver(mysql_async::DriverError::ConnectionClosed)) => {
            DbError::Unreachable(message)
        }
        _ => DbError::Other(message),
    }
}

/// What we were doing, if that is there, and what went wrong. The driver
/// repeats the server's text in its own, so that one is left out.
fn message(e: &anyhow::Error) -> String {
    let server = |c: &(dyn std::error::Error + 'static)| match c.downcast_ref() {
        Some(mysql_async::Error::Server(s)) if ACCESS_DENIED.contains(&s.code) => {
            Some(s.to_string())
        }
        Some(mysql_async::Error::Server(s)) => Some(s.message.clone()),
        _ => None,
    };
    let mut parts = Vec::new();
    for cause in e.chain() {
        if let Some(said) = server(cause) {
            parts.push(said);
            return parts.join(": ");
        }
        parts.push(cause.to_string());
    }
    format!("{e:#}")
}

/// The key condition with its values as driver parameters.
fn key_condition(key: &RowKey) -> (String, Params) {
    let (cond, values) = SQL.key_parts(key);
    (
        cond,
        Params::Positional(values.iter().map(to_value).collect()),
    )
}

fn to_value(v: &EditValue) -> Value {
    match v {
        EditValue::Null => Value::NULL,
        EditValue::Text(s) => Value::Bytes(s.clone().into_bytes()),
    }
}

fn column_meta(c: &Column) -> ColumnMeta {
    let table = c.org_table_str();
    let column = c.org_name_str();
    ColumnMeta {
        name: c.name_str().into_owned(),
        type_name: type_name(c),
        origin: (!table.is_empty() && !column.is_empty()).then(|| ColumnOrigin {
            database: c.schema_str().into_owned(),
            table: table.into_owned(),
            column: column.into_owned(),
        }),
    }
}

fn type_name(col: &Column) -> String {
    let raw = format!("{:?}", col.column_type());
    raw.trim_start_matches("MYSQL_TYPE_").to_string()
}

fn is_binary_column(col: &Column) -> bool {
    col.character_set() == BINARY_CHARSET
        && matches!(
            col.column_type(),
            ColumnType::MYSQL_TYPE_TINY_BLOB
                | ColumnType::MYSQL_TYPE_MEDIUM_BLOB
                | ColumnType::MYSQL_TYPE_LONG_BLOB
                | ColumnType::MYSQL_TYPE_BLOB
                | ColumnType::MYSQL_TYPE_VAR_STRING
                | ColumnType::MYSQL_TYPE_STRING
                | ColumnType::MYSQL_TYPE_VARCHAR
                | ColumnType::MYSQL_TYPE_BIT
                | ColumnType::MYSQL_TYPE_GEOMETRY
        )
}

fn convert_row(row: Row, columns: &[Column], truncate: bool) -> Vec<Cell> {
    row.unwrap()
        .into_iter()
        .enumerate()
        .map(|(i, v)| {
            let binary = columns.get(i).is_some_and(is_binary_column);
            let date_only = columns
                .get(i)
                .is_some_and(|c| c.column_type() == ColumnType::MYSQL_TYPE_DATE);
            convert_value(v, binary, truncate, date_only)
        })
        .collect()
}

/// `date_only` (a DATE column) leaves out the zero time the binary protocol
/// sends with a date, so a fetched row reads as the grid shows it.
fn convert_value(value: Value, binary: bool, truncate: bool, date_only: bool) -> Cell {
    match value {
        Value::NULL => Cell::Null,
        Value::Bytes(bytes) => {
            if binary {
                return binary_cell(&bytes);
            }
            match String::from_utf8(bytes) {
                Ok(mut s) => {
                    if truncate && s.chars().count() > MAX_CELL_CHARS {
                        s = s.chars().take(MAX_CELL_CHARS).collect::<String>() + "…";
                    }
                    Cell::Text(s)
                }
                Err(e) => binary_cell(e.as_bytes()),
            }
        }
        Value::Int(i) => Cell::Text(i.to_string()),
        Value::UInt(u) => Cell::Text(u.to_string()),
        Value::Float(f) => Cell::Text(f.to_string()),
        Value::Double(d) => Cell::Text(d.to_string()),
        Value::Date(y, mo, d, 0, 0, 0, 0) if date_only => {
            Cell::Text(format!("{y:04}-{mo:02}-{d:02}"))
        }
        Value::Date(y, mo, d, h, mi, s, us) => Cell::Text(if us > 0 {
            format!("{y:04}-{mo:02}-{d:02} {h:02}:{mi:02}:{s:02}.{us:06}")
        } else {
            format!("{y:04}-{mo:02}-{d:02} {h:02}:{mi:02}:{s:02}")
        }),
        Value::Time(neg, days, h, mi, s, us) => {
            let hours = days * 24 + h as u32;
            let sign = if neg { "-" } else { "" };
            Cell::Text(if us > 0 {
                format!("{sign}{hours:02}:{mi:02}:{s:02}.{us:06}")
            } else {
                format!("{sign}{hours:02}:{mi:02}:{s:02}")
            })
        }
    }
}

fn binary_cell(bytes: &[u8]) -> Cell {
    const PREVIEW: usize = 32;
    let mut preview = String::from("0x");
    for b in bytes.iter().take(PREVIEW) {
        preview.push_str(&format!("{b:02X}"));
    }
    if bytes.len() > PREVIEW {
        preview.push('…');
    }
    Cell::Binary {
        len: bytes.len(),
        preview,
    }
}

/// Goes to `database`, if one is given.
async fn use_database(conn: &mut Conn, database: Option<&str>) -> Result<()> {
    if let Some(db) = database.filter(|d| !d.is_empty()) {
        let sql = format!("USE {}", SQL.quote_ident(db));
        conn.query_drop(sql).await?;
    }
    Ok(())
}

fn has_status(conn: &Conn, flag: StatusFlags) -> bool {
    conn.last_ok_packet()
        .is_some_and(|ok| ok.status_flags().contains(flag))
}

/// Runs `script` on `conn`, after `USE database` if one is given.
///
/// The server is told how many rows are of use: it would send all the others
/// too, and they have to be read before the connection can do anything else.
async fn run_sql(
    conn: &mut Conn,
    server: DriverKind,
    script: &str,
    database: Option<&str>,
    max_rows: usize,
    first: &FirstRows,
) -> Result<Vec<ResultSet>, DbError> {
    use_database(conn, database).await.map_err(db_error)?;
    // One more, to know that there are more.
    let most = max_rows.saturating_add(1);
    limited(conn, server, script, most, async |conn, sql| {
        read_sets(conn, sql, max_rows, first).await
    })
    .await
}

/// Has `read` send `script` with a limit of `most` rows for each query. An
/// error is about what the user wrote.
async fn limited<T>(
    conn: &mut Conn,
    server: DriverKind,
    script: &str,
    most: usize,
    read: impl AsyncFnOnce(&mut Conn, &str) -> Result<T>,
) -> Result<T, DbError> {
    if conn.last_ok_packet().is_none() {
        // After an error the driver no longer knows the status.
        let asked = conn.query_drop("DO 0").await;
        asked.map_err(|e| db_error(e.into()))?;
    }
    let backslash_escapes = !has_status(conn, StatusFlags::SERVER_STATUS_NO_BACKSLASH_ESCAPES);
    let limited = limit_rows(server, script, most, backslash_escapes);
    let result = read(conn, &limited.sql).await;
    result.map_err(|e| match db_error(e) {
        DbError::Query(mut e) => {
            e.message = limited.said_of(script, &e.message);
            DbError::Query(e)
        }
        e => e,
    })
}

async fn read_sets(
    conn: &mut Conn,
    sql: &str,
    max_rows: usize,
    first: &FirstRows,
) -> Result<Vec<ResultSet>> {
    let start = Instant::now();
    let mut mark = start;
    let mut first = Some(first);
    let mut result = conn.query_iter(sql).await?;
    let mut sets = Vec::new();

    // `columns()` is `Some` as long as an (unread) result set is pending, even
    // for statements without rows. `is_empty()` is no use here: it already
    // returns `true` before the last OK set has been read.
    while let Some(raw_columns) = result.columns() {
        let columns: Vec<ColumnMeta> = raw_columns.iter().map(column_meta).collect();
        // Read these before `reduce`, because after it the next set is already pending.
        let affected_rows = result.affected_rows();
        let last_insert_id = result.last_insert_id().filter(|id| *id != 0);

        let (rows, truncated) = result
            .reduce(
                (Vec::new(), false),
                |(mut rows, mut truncated), row: Row| {
                    if rows.len() < max_rows {
                        rows.push(convert_row(row, &raw_columns, true));
                        if let Some(first) = first {
                            first.offer(start, &columns, &rows);
                        }
                    } else {
                        truncated = true;
                    }
                    (rows, truncated)
                },
            )
            .await?;

        if !rows.is_empty() {
            first = None;
        }
        let now = Instant::now();
        sets.push(ResultSet {
            columns,
            rows: rows.into(),
            truncated,
            affected_rows,
            last_insert_id,
            elapsed: now - mark,
        });
        mark = now;
    }
    // When a statement after the first fails, the driver ends the result
    // sets quietly and only reports that error with the next command. Send
    // one that does nothing, so the script fails as it did.
    drop(result);
    conn.query_drop("DO 0").await?;
    Ok(sets)
}

/// A statement changes something in a read-only transaction.
const READ_ONLY_TRANSACTION: u16 = 1792;
/// `SET TRANSACTION` in a transaction.
const TRANSACTION_IS_OPEN: u16 = 1568;

/// Runs a query for the second time, in a read-only transaction of its own.
///
/// `SET TRANSACTION` is about the next transaction only: the query itself. With
/// a `START TRANSACTION` the session would lose its `LOCK TABLES`. The
/// `ROLLBACK` ends what is open with `autocommit = 0`, and else it takes back
/// the `SET`, which stays when the query did not get to a transaction.
async fn again<T>(
    conn: &mut Conn,
    database: Option<&str>,
    read: impl AsyncFnOnce(&mut Conn) -> Result<T, DbError>,
) -> Result<T, DbError> {
    let ask = |e: mysql_async::Error| db_error(e.into());
    conn.query_drop("DO 0").await.map_err(ask)?;
    if has_status(conn, StatusFlags::SERVER_STATUS_IN_TRANS) {
        return Err(DbError::Other(IN_TRANSACTION.into()));
    }
    use_database(conn, database).await.map_err(db_error)?;
    conn.query_drop("SET TRANSACTION READ ONLY")
        .await
        .map_err(|e| match e {
            mysql_async::Error::Server(e) if e.code == TRANSACTION_IS_OPEN => {
                DbError::Other(IN_TRANSACTION.into())
            }
            e => ask(e),
        })?;
    let result = read(conn).await;
    // Whatever `completion_type` is.
    let ended = conn.query_drop("ROLLBACK AND NO CHAIN NO RELEASE").await;
    match result {
        Err(DbError::Query(e)) if e.code == Some(READ_ONLY_TRANSACTION.to_string()) => {
            Err(DbError::OnlyOnce(OnlyOnce::ChangesSomething))
        }
        result => {
            ended.map_err(ask)?;
            result
        }
    }
}

/// All rows of one query, in parts.
async fn read_all(conn: &mut Conn, sql: &str, sink: &mut dyn RowSink) -> Result<()> {
    let mut result = conn.query_iter(sql).await?;
    let raw_columns = result.columns().unwrap_or_default();
    let columns: Vec<ColumnMeta> = raw_columns.iter().map(column_meta).collect();
    let mut send = |rows: Vec<Vec<Cell>>| {
        let part = ResultSet {
            columns: columns.clone(),
            rows: rows.into(),
            ..ResultSet::default()
        };
        sink.rows(&part).map_err(anyhow::Error::new)
    };
    let mut rows = Vec::new();
    while let Some(row) = result.next().await? {
        rows.push(convert_row(row, &raw_columns, false));
        if rows.len() == PART {
            send(std::mem::take(&mut rows))?;
        }
    }
    send(rows)
}

/// A connection of its own for one SQL tab, outside the pool, so nothing
/// resets it between runs.
pub struct MySqlSession {
    conn: tokio::sync::Mutex<Option<Conn>>,
    /// Set while a call uses `conn`. Still set when that is free: the call was
    /// dropped halfway, and its answer is still to come.
    in_use: AtomicBool,
    /// To end from outside what it runs.
    opts: Opts,
    /// To ask about this session without using it.
    pool: Pool,
    /// The id of this connection, and the [`SERVER`] it is on.
    on_server: Option<(u64, String)>,
    server: DriverKind,
}

impl MySqlSession {
    async fn with_conn<T>(
        &self,
        f: impl AsyncFnOnce(&mut Conn) -> Result<T, DbError>,
    ) -> Result<T, DbError> {
        let mut guard = self.conn.lock().await;
        let conn = guard
            .as_mut()
            .filter(|_| !self.in_use.load(Ordering::Relaxed))
            .ok_or_else(|| DbError::Unreachable("The session is closed".into()))?;
        self.in_use.store(true, Ordering::Relaxed);
        let result = f(conn).await;
        self.in_use.store(false, Ordering::Relaxed);
        result
    }

    /// Runs one statement that gives nothing.
    async fn send(&self, sql: &str) -> Result<(), DbError> {
        self.with_conn(async |c| c.query_drop(sql).await.map_err(|e| db_error(e.into())))
            .await
    }
}

/// Closes a connection whose query is still running. The server only sees that
/// a connection is gone when it has a row to send, and the driver reads all
/// rows first, so another connection ends it.
async fn give_up(conn: Conn, opts: Opts, on_server: Option<(u64, String)>) {
    let end = async {
        let Some((id, server)) = on_server else {
            return Ok(());
        };
        let mut other = Conn::new(opts).await?;
        let here: Option<String> = other.query_first(format!("SELECT {SERVER}")).await?;
        // On another server that number is of someone else.
        if here == Some(server) {
            other.query_drop(format!("KILL {id}")).await?;
        }
        other.disconnect().await
    };
    // When it fails there is no other way: the query goes on to its end.
    let _ = tokio::time::timeout(CONNECT_TIMEOUT, end).await;
    drop(conn);
}

#[async_trait]
impl Session for MySqlSession {
    async fn run(
        &self,
        sql: &str,
        database: Option<&str>,
        max_rows: usize,
        first: &FirstRows,
    ) -> Result<Vec<ResultSet>, DbError> {
        self.with_conn(async |c| run_sql(c, self.server, sql, database, max_rows, first).await)
            .await
    }

    async fn run_again(
        &self,
        sql: &str,
        database: Option<&str>,
        max_rows: usize,
    ) -> Result<Vec<ResultSet>, DbError> {
        let first = FirstRows::default();
        self.with_conn(async |c| {
            again(c, database, async |c| {
                run_sql(c, self.server, sql, None, max_rows, &first).await
            })
            .await
        })
        .await
    }

    async fn read_all(
        &self,
        sql: &str,
        database: Option<&str>,
        sink: &mut dyn RowSink,
    ) -> Result<(), DbError> {
        self.with_conn(async |c| {
            again(c, database, async |c| {
                // `sql_select_limit` would leave out rows without a word. A
                // LIMIT goes before it, and the session keeps its setting.
                limited(c, self.server, sql, usize::MAX, async |c, sql| {
                    read_all(c, sql, sink).await
                })
                .await
            })
            .await
        })
        .await
    }

    async fn begin(&self) -> Result<(), DbError> {
        self.send("START TRANSACTION").await
    }

    async fn commit(&self) -> Result<(), DbError> {
        self.send("COMMIT").await
    }

    async fn rollback(&self) -> Result<(), DbError> {
        self.send("ROLLBACK").await
    }

    async fn in_transaction(&self) -> Result<bool, DbError> {
        // The server sends its transaction state with every OK packet; a
        // statement that does nothing fetches a fresh one.
        self.with_conn(async |c| {
            let asked = c.query_drop("DO 0").await;
            asked.map_err(|e| db_error(e.into()))?;
            Ok(has_status(c, StatusFlags::SERVER_STATUS_IN_TRANS))
        })
        .await
    }

    async fn current_database(&self) -> Result<Option<String>, DbError> {
        // Not `SELECT DATABASE()`: on this connection a SELECT changes what
        // the user's next statement gets from FOUND_ROWS() and ROW_COUNT().
        let guard = self.conn.lock().await;
        if guard.is_none() {
            return Err(DbError::Unreachable("The session is closed".into()));
        }
        let unknown = || DbError::Other("The server does not show this session".into());
        let (id, server) = self.on_server.as_ref().ok_or_else(unknown)?;
        let ask = async {
            let mut other = self.pool.get_conn().await?;
            let sql =
                format!("SELECT {SERVER}, DB FROM information_schema.PROCESSLIST WHERE ID = {id}");
            other.query_first(sql).await
        };
        let row: Option<(String, Option<String>)> = tokio::time::timeout(DATABASE_TIMEOUT, ask)
            .await
            .map_err(|_| DbError::TimedOut("No answer about the session".into()))?
            .map_err(|e: mysql_async::Error| db_error(e.into()))?;
        match row {
            Some((on, database)) if on == *server => Ok(database),
            _ => Err(unknown()),
        }
    }

    async fn close(&self) -> Result<(), DbError> {
        let Some(mut conn) = self.conn.lock().await.take() else {
            return Ok(());
        };
        if self.in_use.load(Ordering::Relaxed) {
            let (opts, on_server) = (self.opts.clone(), self.on_server.clone());
            // Who closes it may not wait that long, but it does go on.
            let _ = tokio::spawn(give_up(conn, opts, on_server)).await;
            return Ok(());
        }
        // The server rolls back on disconnect too; saying it first is clearer.
        let _ = conn.query_drop("ROLLBACK").await;
        conn.disconnect().await.map_err(|e| db_error(e.into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn refuses_a_postgres_connection() {
        let cfg = ConnectionConfig::new(DriverKind::Postgres);
        let refused = MySqlConnector.connect(&cfg).await.err();
        assert!(matches!(refused, Some(DbError::Other(_))), "{refused:?}");
    }

    #[test]
    fn connects_to_the_host_and_port_of_the_settings_only() {
        for host in ["localhost", "127.0.0.1", "db.example.com"] {
            for use_tls in [false, true] {
                let mut cfg = ConnectionConfig::new(DriverKind::MySql);
                cfg.host = host.into();
                cfg.port = 3307;
                cfg.use_tls = use_tls;
                let opts = options(&cfg);
                assert_eq!((opts.ip_or_hostname(), opts.tcp_port()), (host, 3307));
                assert!(!opts.prefer_socket(), "{host}");
                assert_eq!(opts.socket(), None);
            }
        }
    }

    #[test]
    fn formats_values() {
        assert!(matches!(
            convert_value(Value::NULL, false, true, false),
            Cell::Null
        ));
        match convert_value(Value::Bytes(b"hello".to_vec()), false, true, false) {
            Cell::Text(s) => assert_eq!(s, "hello"),
            other => panic!("unexpected: {other:?}"),
        }
        match convert_value(Value::Bytes(vec![0xff, 0x00]), false, true, false) {
            Cell::Binary { len, preview } => {
                assert_eq!(len, 2);
                assert_eq!(preview, "0xFF00");
            }
            other => panic!("unexpected: {other:?}"),
        }
        match convert_value(Value::Time(true, 1, 2, 3, 4, 0), false, true, false) {
            Cell::Text(s) => assert_eq!(s, "-26:03:04"),
            other => panic!("unexpected: {other:?}"),
        }
    }

    fn cell_of(value: Value, ty: ColumnType) -> Cell {
        convert_value(value, false, true, ty == ColumnType::MYSQL_TYPE_DATE)
    }

    /// The binary protocol (used to fetch a row) sends a DATE as a date
    /// with a zero time; it must read as the grid shows it.
    #[test]
    fn dates_read_without_a_time() {
        let date = Value::Date(2025, 2, 3, 0, 0, 0, 0);
        assert!(matches!(
            cell_of(date.clone(), ColumnType::MYSQL_TYPE_DATE),
            Cell::Text(s) if s == "2025-02-03"
        ));
        assert!(matches!(
            cell_of(date, ColumnType::MYSQL_TYPE_DATETIME),
            Cell::Text(s) if s == "2025-02-03 00:00:00"
        ));
    }
}
