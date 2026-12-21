//! MySQL and MariaDB driver based on `mysql_async`.
//!
//! Both servers speak the same wire protocol, so one implementation is enough.
//! After connecting we use `VERSION()` to detect which flavor it really is.

use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow};
use async_trait::async_trait;
use mysql_async::consts::ColumnType;
use mysql_async::prelude::*;
use mysql_async::{Column, OptsBuilder, Pool, PoolConstraints, PoolOpts, Row, SslOpts, Value};

use super::{
    Cell, ColumnInfo, ColumnMeta, Connection, IndexInfo, ResultSet, ServerInfo, TableInfo,
    TableKind, TableStructure,
};
use crate::config::{ConnectionConfig, DriverKind};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const BINARY_CHARSET: u16 = 63;
const MAX_CELL_CHARS: usize = 10_000;

pub struct MySqlConnection {
    pool: Pool,
    info: ServerInfo,
}

impl MySqlConnection {
    pub async fn connect(cfg: &ConnectionConfig) -> Result<Self> {
        let mut builder = OptsBuilder::default()
            .ip_or_hostname(cfg.host.clone())
            .tcp_port(cfg.port)
            .user(Some(cfg.user.clone()))
            .pass(Some(cfg.password.clone()).filter(|p| !p.is_empty()))
            .db_name(cfg.database.clone().filter(|d| !d.is_empty()))
            .pool_opts(
                PoolOpts::default()
                    .with_constraints(PoolConstraints::new(0, 8).expect("valid pool limits")),
            );
        if cfg.use_tls {
            builder = builder.ssl_opts(Some(
                SslOpts::default().with_danger_accept_invalid_certs(cfg.tls_accept_invalid_certs),
            ));
        }

        let pool = Pool::new(builder);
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
            info: ServerInfo { version, flavor },
        })
    }
}

#[async_trait]
impl Connection for MySqlConnection {
    fn server_info(&self) -> &ServerInfo {
        &self.info
    }

    async fn list_databases(&self) -> Result<Vec<String>> {
        let mut conn = self.pool.get_conn().await?;
        Ok(conn.query("SHOW DATABASES").await?)
    }

    async fn list_tables(&self, database: &str) -> Result<Vec<TableInfo>> {
        let mut conn = self.pool.get_conn().await?;
        let rows: Vec<(String, String, Option<String>, Option<u64>, Option<String>)> = conn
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

    async fn table_structure(&self, database: &str, table: &str) -> Result<TableStructure> {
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
                quote_ident(database),
                quote_ident(table)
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

    async fn execute(
        &self,
        sql: &str,
        database: Option<&str>,
        max_rows: usize,
    ) -> Result<Vec<ResultSet>> {
        let mut conn = self.pool.get_conn().await?;
        if let Some(db) = database.filter(|d| !d.is_empty()) {
            conn.query_drop(format!("USE {}", quote_ident(db))).await?;
        }

        let mut mark = Instant::now();
        let mut result = conn.query_iter(sql).await?;
        let mut sets = Vec::new();

        // `columns()` is `Some` as long as an (unread) result set is pending, even
        // for statements without rows. `is_empty()` is no use here: it already
        // returns `true` before the last OK set has been read.
        while let Some(raw_columns) = result.columns() {
            let columns: Vec<ColumnMeta> = raw_columns
                .iter()
                .map(|c| ColumnMeta {
                    name: c.name_str().into_owned(),
                    type_name: type_name(c),
                })
                .collect();
            // Read these before `reduce`, because after it the next set is already pending.
            let affected_rows = result.affected_rows();
            let last_insert_id = result.last_insert_id().filter(|id| *id != 0);

            let (rows, truncated) = result
                .reduce(
                    (Vec::new(), false),
                    |(mut rows, mut truncated), row: Row| {
                        if rows.len() < max_rows {
                            rows.push(convert_row(row, &raw_columns));
                        } else {
                            truncated = true;
                        }
                        (rows, truncated)
                    },
                )
                .await?;

            let now = Instant::now();
            sets.push(ResultSet {
                columns,
                rows,
                truncated,
                affected_rows,
                last_insert_id,
                elapsed: now - mark,
            });
            mark = now;
        }
        Ok(sets)
    }

    fn select_table_sql(
        &self,
        database: &str,
        table: &str,
        filter: &str,
        order_by: &str,
        limit: usize,
    ) -> String {
        let mut sql = format!(
            "SELECT * FROM {}.{}",
            quote_ident(database),
            quote_ident(table)
        );
        if !filter.trim().is_empty() {
            sql.push_str(&format!(" WHERE {}", filter.trim()));
        }
        if !order_by.trim().is_empty() {
            sql.push_str(&format!(" ORDER BY {}", order_by.trim()));
        }
        sql.push_str(&format!(" LIMIT {limit}"));
        sql
    }

    async fn close(&self) -> Result<()> {
        self.pool.clone().disconnect().await?;
        Ok(())
    }
}

/// Wraps an identifier in backticks (escaping backticks inside it).
pub fn quote_ident(ident: &str) -> String {
    format!("`{}`", ident.replace('`', "``"))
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

fn convert_row(row: Row, columns: &[Column]) -> Vec<Cell> {
    row.unwrap()
        .into_iter()
        .enumerate()
        .map(|(i, v)| {
            let binary = columns.get(i).is_some_and(is_binary_column);
            convert_value(v, binary)
        })
        .collect()
}

fn convert_value(value: Value, binary: bool) -> Cell {
    match value {
        Value::NULL => Cell::Null,
        Value::Bytes(bytes) => {
            if binary {
                return binary_cell(&bytes);
            }
            match String::from_utf8(bytes) {
                Ok(mut s) => {
                    if s.chars().count() > MAX_CELL_CHARS {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_identifiers() {
        assert_eq!(quote_ident("users"), "`users`");
        assert_eq!(quote_ident("we`ird"), "`we``ird`");
    }

    #[test]
    fn formats_values() {
        assert!(matches!(convert_value(Value::NULL, false), Cell::Null));
        match convert_value(Value::Bytes(b"hello".to_vec()), false) {
            Cell::Text(s) => assert_eq!(s, "hello"),
            other => panic!("unexpected: {other:?}"),
        }
        match convert_value(Value::Bytes(vec![0xff, 0x00]), false) {
            Cell::Binary { len, preview } => {
                assert_eq!(len, 2);
                assert_eq!(preview, "0xFF00");
            }
            other => panic!("unexpected: {other:?}"),
        }
        match convert_value(Value::Time(true, 1, 2, 3, 4, 0), false) {
            Cell::Text(s) => assert_eq!(s, "-26:03:04"),
            other => panic!("unexpected: {other:?}"),
        }
    }
}
