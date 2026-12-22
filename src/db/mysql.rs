//! MySQL and MariaDB driver based on `mysql_async`.
//!
//! Both servers speak the same wire protocol, so one implementation is enough.
//! After connecting we use `VERSION()` to detect which flavor it really is.

use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use async_trait::async_trait;
use mysql_async::consts::ColumnType;
use mysql_async::prelude::*;
use mysql_async::{
    Column, OptsBuilder, Params, Pool, PoolConstraints, PoolOpts, Row, SslOpts, Value,
};

use super::{
    Cell, ColumnInfo, ColumnMeta, ColumnOrigin, Connection, EditValue, ForeignKey, IndexInfo,
    PeekRow, ResultSet, RowEdit, RowKey, ServerInfo, TableInfo, TableKind, TableProps,
    TableStructure,
};
use crate::config::{ConnectionConfig, ConnectionMode, DriverKind};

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

    async fn table_properties(&self, database: &str, table: &str) -> Result<TableProps> {
        let mut conn = self.pool.get_conn().await?;
        // MySQL 8 caches these statistics for a day by default; MariaDB has
        // no such cache (nor the variable).
        if self.server_info().flavor == DriverKind::MySql {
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
            bail!("Table {database}.{table} not found");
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

    async fn count_rows(&self, database: &str, table: &str) -> Result<u64> {
        let mut conn = self.pool.get_conn().await?;
        let count: Option<u64> = conn
            .query_first(format!(
                "SELECT COUNT(*) FROM {}",
                table_ref(database, table)
            ))
            .await?;
        Ok(count.unwrap_or(0))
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

    async fn fetch_row(&self, database: &str, table: &str, key: &RowKey) -> Result<Vec<Cell>> {
        let (cond, params) = key_condition(key);
        let sql = format!(
            "SELECT * FROM {} WHERE {cond} LIMIT 2",
            table_ref(database, table)
        );
        let mut conn = self.pool.get_conn().await?;
        let rows: Vec<Row> = conn.exec(sql, params).await?;
        match rows.len() {
            0 => bail!("Row {} not found; it may have been deleted", key.label()),
            1 => {}
            _ => bail!("More than one row matches {}", key.label()),
        }
        let row = rows.into_iter().next().expect("one row");
        let columns = row.columns();
        Ok(convert_row(row, &columns, false))
    }

    async fn foreign_keys(&self, database: &str) -> Result<Vec<ForeignKey>> {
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

    async fn fetch_referenced(
        &self,
        database: &str,
        table: &str,
        key: &RowKey,
    ) -> Result<Option<PeekRow>> {
        let (cond, params) = key_condition(key);
        let sql = format!(
            "SELECT * FROM {} WHERE {cond} LIMIT 1",
            table_ref(database, table)
        );
        let mut conn = self.pool.get_conn().await?;
        let row: Option<Row> = conn.exec_first(sql, params).await?;
        Ok(row.map(|row| {
            let columns = row.columns();
            let meta = columns.iter().map(column_meta).collect();
            (meta, convert_row(row, &columns, true))
        }))
    }

    async fn apply_edit(&self, edit: &RowEdit) -> Result<u64> {
        if let RowEdit::Update { set, .. } = edit
            && set.is_empty()
        {
            bail!("Nothing to update");
        }
        let (sql, params) = edit_sql(edit);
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
                    table_ref(database, table)
                );
                let found: Option<u8> = conn.exec_first(sql, params).await?;
                if found.is_none() {
                    bail!(
                        "Row {} not found; it may have been deleted or its key changed",
                        key.label()
                    );
                }
                Ok(0)
            }
            RowEdit::Delete { key, .. } => bail!(
                "Row {} not found; it may have been deleted or its key changed",
                key.label()
            ),
            RowEdit::Insert { .. } => Ok(0),
        }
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

fn table_ref(database: &str, table: &str) -> String {
    format!("{}.{}", quote_ident(database), quote_ident(table))
}

/// `` `a` = ? AND `b` = ? `` and the key values that go with it.
fn key_parts(key: &RowKey) -> (String, Vec<EditValue>) {
    let cond = key
        .0
        .iter()
        .map(|(c, _)| format!("{} = ?", quote_ident(c)))
        .collect::<Vec<_>>()
        .join(" AND ");
    let values = key
        .0
        .iter()
        .map(|(_, v)| EditValue::Text(v.clone()))
        .collect();
    (cond, values)
}

/// The key condition with its values as driver parameters.
fn key_condition(key: &RowKey) -> (String, Params) {
    let (cond, values) = key_parts(key);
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

/// The SQL for a row edit, with `?` placeholders, and the values that go
/// with them in order.
pub fn edit_sql(edit: &RowEdit) -> (String, Vec<EditValue>) {
    match edit {
        RowEdit::Update {
            database,
            table,
            key,
            set,
        } => {
            let assignments = set
                .iter()
                .map(|(c, _)| format!("{} = ?", quote_ident(c)))
                .collect::<Vec<_>>()
                .join(", ");
            let (cond, key_values) = key_parts(key);
            let sql = format!(
                "UPDATE {} SET {assignments} WHERE {cond} LIMIT 1",
                table_ref(database, table)
            );
            let params = set
                .iter()
                .map(|(_, v)| v.clone())
                .chain(key_values)
                .collect();
            (sql, params)
        }
        RowEdit::Insert {
            database,
            table,
            values,
        } => {
            let columns = values
                .iter()
                .map(|(c, _)| quote_ident(c))
                .collect::<Vec<_>>()
                .join(", ");
            let marks = vec!["?"; values.len()].join(", ");
            let sql = format!(
                "INSERT INTO {} ({columns}) VALUES ({marks})",
                table_ref(database, table)
            );
            (sql, values.iter().map(|(_, v)| v.clone()).collect())
        }
        RowEdit::Delete {
            database,
            table,
            key,
        } => {
            let (cond, key_values) = key_parts(key);
            let sql = format!(
                "DELETE FROM {} WHERE {cond} LIMIT 1",
                table_ref(database, table)
            );
            (sql, key_values)
        }
    }
}

/// A MySQL string literal, for showing SQL to the user (never executed).
pub fn literal(v: &EditValue) -> String {
    match v {
        EditValue::Null => "NULL".into(),
        EditValue::Text(s) => {
            let mut out = String::with_capacity(s.len() + 2);
            out.push('\'');
            for ch in s.chars() {
                match ch {
                    '\\' => out.push_str("\\\\"),
                    '\'' => out.push_str("\\'"),
                    '\n' => out.push_str("\\n"),
                    '\r' => out.push_str("\\r"),
                    '\t' => out.push_str("\\t"),
                    '\0' => out.push_str("\\0"),
                    c => out.push(c),
                }
            }
            out.push('\'');
            out
        }
    }
}

/// The SQL of a row edit with the values filled in, for display only.
pub fn preview_sql(edit: &RowEdit) -> String {
    let (sql, params) = edit_sql(edit);
    let mut params = params.iter();
    let mut out = String::with_capacity(sql.len() + 32);
    let mut in_ident = false;
    for ch in sql.chars() {
        match ch {
            '`' => {
                in_ident = !in_ident;
                out.push(ch);
            }
            '?' if !in_ident => match params.next() {
                Some(v) => out.push_str(&literal(v)),
                None => out.push('?'),
            },
            c => out.push(c),
        }
    }
    out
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
            convert_value(v, binary, truncate)
        })
        .collect()
}

fn convert_value(value: Value, binary: bool, truncate: bool) -> Cell {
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

    fn key(pairs: &[(&str, &str)]) -> RowKey {
        RowKey(
            pairs
                .iter()
                .map(|(c, v)| (c.to_string(), v.to_string()))
                .collect(),
        )
    }

    #[test]
    fn edit_sql_update_uses_all_key_columns() {
        let edit = RowEdit::Update {
            database: "d".into(),
            table: "t".into(),
            key: key(&[("k1", "1"), ("k2", "x")]),
            set: vec![("a".into(), EditValue::Null)],
        };
        let (sql, params) = edit_sql(&edit);
        assert_eq!(
            sql,
            "UPDATE `d`.`t` SET `a` = ? WHERE `k1` = ? AND `k2` = ? LIMIT 1"
        );
        assert_eq!(
            params,
            [
                EditValue::Null,
                EditValue::Text("1".into()),
                EditValue::Text("x".into())
            ]
        );
    }

    #[test]
    fn edit_sql_insert_empty_uses_empty_values() {
        let edit = RowEdit::Insert {
            database: "d".into(),
            table: "t".into(),
            values: vec![],
        };
        assert_eq!(edit_sql(&edit).0, "INSERT INTO `d`.`t` () VALUES ()");
    }

    #[test]
    fn edit_sql_delete_is_limited_to_one_row() {
        let edit = RowEdit::Delete {
            database: "d".into(),
            table: "t".into(),
            key: key(&[("id", "42")]),
        };
        assert_eq!(
            edit_sql(&edit).0,
            "DELETE FROM `d`.`t` WHERE `id` = ? LIMIT 1"
        );
    }

    #[test]
    fn preview_escapes_quotes() {
        let edit = RowEdit::Update {
            database: "d".into(),
            table: "we?rd".into(),
            key: key(&[("id", "7")]),
            set: vec![("name".into(), EditValue::Text("O'Brien\\".into()))],
        };
        assert_eq!(
            preview_sql(&edit),
            "UPDATE `d`.`we?rd` SET `name` = 'O\\'Brien\\\\' WHERE `id` = '7' LIMIT 1"
        );
    }

    #[test]
    fn quotes_identifiers() {
        assert_eq!(quote_ident("users"), "`users`");
        assert_eq!(quote_ident("we`ird"), "`we``ird`");
    }

    #[test]
    fn formats_values() {
        assert!(matches!(
            convert_value(Value::NULL, false, true),
            Cell::Null
        ));
        match convert_value(Value::Bytes(b"hello".to_vec()), false, true) {
            Cell::Text(s) => assert_eq!(s, "hello"),
            other => panic!("unexpected: {other:?}"),
        }
        match convert_value(Value::Bytes(vec![0xff, 0x00]), false, true) {
            Cell::Binary { len, preview } => {
                assert_eq!(len, 2);
                assert_eq!(preview, "0xFF00");
            }
            other => panic!("unexpected: {other:?}"),
        }
        match convert_value(Value::Time(true, 1, 2, 3, 4, 0), false, true) {
            Cell::Text(s) => assert_eq!(s, "-26:03:04"),
            other => panic!("unexpected: {other:?}"),
        }
    }
}
