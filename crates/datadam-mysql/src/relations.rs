//! How a table is related to others, and the rows found by a foreign key.
//! These reads can have a time limit that the server itself enforces.

use std::time::Duration;

use anyhow::Result;
use mysql_async::prelude::*;
use mysql_async::{Conn, Params, Row};

use datadam_core::domain::{
    DriverKind, ForeignKey, IncomingKey, PeekRow, ReferringRows, RowKey, TableRelations,
};
use datadam_core::error::DbError;

use crate::{MySqlConnection, SQL, column_meta, convert_row, db_error, key_condition};

/// The server stopped a statement at its time limit: MySQL's code, MariaDB's
/// code, and a lock that did not come in time.
const TIMED_OUT: [u16; 3] = [3024, 1969, 1205];

/// A row of `KEY_COLUMN_USAGE`: database, table, key, column, and the
/// database, table and column it refers to.
type KeyRow = (
    String,
    String,
    String,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
);

const KEY_COLUMNS: &str = "TABLE_SCHEMA, TABLE_NAME, CONSTRAINT_NAME, COLUMN_NAME, \
     REFERENCED_TABLE_SCHEMA, REFERENCED_TABLE_NAME, REFERENCED_COLUMN_NAME \
     FROM information_schema.KEY_COLUMN_USAGE";

/// `SELECT {rest}` that the server stops after `time_limit`. The limit is part
/// of the statement, so it ends with it.
fn select(flavor: DriverKind, rest: &str, time_limit: Option<Duration>) -> String {
    // 0 would mean no limit at all.
    let millis = time_limit.map(|t| t.as_millis().clamp(1, u32::MAX.into()));
    match (millis, flavor) {
        (None, _) => format!("SELECT {rest}"),
        (Some(ms), DriverKind::MariaDb) => format!(
            "SET STATEMENT max_statement_time = {}.{:03} FOR SELECT {rest}",
            ms / 1000,
            ms % 1000
        ),
        (Some(ms), _) => format!("SELECT /*+ MAX_EXECUTION_TIME({ms}) */ {rest}"),
    }
}

/// An error of a statement with a time limit.
fn lookup_error(e: anyhow::Error) -> DbError {
    let code = e.chain().find_map(|c| match c.downcast_ref() {
        Some(mysql_async::Error::Server(s)) => Some(s.code),
        _ => None,
    });
    if code.is_some_and(|c| TIMED_OUT.contains(&c)) {
        return DbError::TimedOut(format!("{e:#}"));
    }
    db_error(e)
}

/// Puts the columns of each key together. `rows` has them in key order.
fn incoming_keys(rows: Vec<KeyRow>) -> Vec<IncomingKey> {
    let mut keys: Vec<IncomingKey> = Vec::new();
    for (database, table, name, column, ref_database, ref_table, ref_column) in rows {
        let ref_column = ref_column.unwrap_or_default();
        // Not just the last one: names that differ only in case sort as equal.
        let known = keys
            .iter_mut()
            .rev()
            .find(|k| k.database == database && k.key.table == table && k.key.name == name);
        match known {
            Some(k) => {
                k.key.columns.push(column);
                k.key.ref_columns.push(ref_column);
            }
            None => keys.push(IncomingKey {
                database,
                key: ForeignKey {
                    name,
                    table,
                    columns: vec![column],
                    ref_database: ref_database.unwrap_or_default(),
                    ref_table: ref_table.unwrap_or_default(),
                    ref_columns: vec![ref_column],
                },
            }),
        }
    }
    keys
}

impl MySqlConnection {
    /// A connection for statements with a time limit.
    async fn limited_conn(&self, time_limit: Option<Duration>) -> Result<Conn> {
        let mut conn = self.pool.get_conn().await?;
        if let Some(limit) = time_limit {
            // Preparing a statement waits for a table that is being altered,
            // and the limit in the statement does not count yet. This does
            // not stay behind: the pool closes a connection after use, and
            // would reset it first if it kept some.
            let seconds = limit.as_millis().div_ceil(1000).clamp(1, 31_536_000);
            conn.query_drop(format!("SET SESSION lock_wait_timeout = {seconds}"))
                .await?;
        }
        Ok(conn)
    }

    async fn table_relations_raw(
        &self,
        database: &str,
        table: &str,
        time_limit: Duration,
    ) -> Result<TableRelations> {
        // MariaDB's catalog compares names without looking at case, also on a
        // server where `Item` and `item` are two tables.
        let is_table = |prefix: &str| {
            format!(
                "{prefix}TABLE_SCHEMA = ? AND {prefix}TABLE_NAME = ? \
                 AND (@@lower_case_table_names <> 0 \
                      OR (BINARY {prefix}TABLE_SCHEMA = ? AND BINARY {prefix}TABLE_NAME = ?))"
            )
        };
        let names = (database, table, database, table);
        let mut conn = self.limited_conn(Some(time_limit)).await?;

        // The table's own keys. Asked apart from the others: with a table name
        // MariaDB only opens that one.
        let own = format!(
            "{KEY_COLUMNS} WHERE {} \
             AND (CONSTRAINT_NAME = 'PRIMARY' OR REFERENCED_TABLE_NAME IS NOT NULL) \
             ORDER BY CONSTRAINT_NAME, ORDINAL_POSITION",
            is_table("")
        );
        let own: Vec<KeyRow> = conn
            .exec(select(self.info.flavor, &own, Some(time_limit)), names)
            .await?;
        let (outgoing, primary): (Vec<_>, Vec<_>) = own
            .into_iter()
            .partition(|(_, _, _, _, _, t, _)| t.is_some());

        let incoming = format!(
            "{KEY_COLUMNS} WHERE {} \
             ORDER BY TABLE_SCHEMA, TABLE_NAME, CONSTRAINT_NAME, ORDINAL_POSITION",
            is_table("REFERENCED_")
        );
        let incoming: Vec<KeyRow> = conn
            .exec(select(self.info.flavor, &incoming, Some(time_limit)), names)
            .await?;

        Ok(TableRelations {
            primary_key: primary.into_iter().map(|row| row.3).collect(),
            outgoing: incoming_keys(outgoing).into_iter().map(|k| k.key).collect(),
            incoming: incoming_keys(incoming),
        })
    }

    pub(crate) async fn table_relations_limited(
        &self,
        database: &str,
        table: &str,
        time_limit: Duration,
    ) -> Result<TableRelations, DbError> {
        self.table_relations_raw(database, table, time_limit)
            .await
            .map_err(lookup_error)
    }

    /// Up to `limit` rows with this key. No `ORDER BY`: with a `LIMIT` it can
    /// make the server walk the primary key instead of using the key's index.
    async fn rows_with_key(
        &self,
        database: &str,
        table: &str,
        key: &RowKey,
        limit: usize,
        time_limit: Option<Duration>,
    ) -> Result<ReferringRows> {
        let (cond, params): (String, Params) = key_condition(key);
        let sql = format!(
            "* FROM {} WHERE {cond} LIMIT {limit}",
            SQL.table_ref(database, table)
        );
        let mut conn = self.limited_conn(time_limit).await?;
        let mut result = conn
            .exec_iter(select(self.info.flavor, &sql, time_limit), params)
            .await?;
        let columns = result.columns().unwrap_or_default();
        let rows: Vec<Row> = result.collect().await?;
        drop(result);
        Ok(ReferringRows {
            columns: columns.iter().map(column_meta).collect(),
            rows: rows
                .into_iter()
                .map(|row| convert_row(row, &columns, true))
                .collect(),
            truncated: false,
        })
    }

    pub(crate) async fn fetch_referring_limited(
        &self,
        database: &str,
        table: &str,
        key: &RowKey,
        limit: usize,
        time_limit: Duration,
    ) -> Result<ReferringRows, DbError> {
        // One more, to know whether there are more.
        let mut found = self
            .rows_with_key(database, table, key, limit + 1, Some(time_limit))
            .await
            .map_err(lookup_error)?;
        found.truncated = found.rows.len() > limit;
        found.rows.truncate(limit);
        Ok(found)
    }

    pub(crate) async fn fetch_referenced_limited(
        &self,
        database: &str,
        table: &str,
        key: &RowKey,
        time_limit: Option<Duration>,
    ) -> Result<Option<PeekRow>, DbError> {
        let mut found = self
            .rows_with_key(database, table, key, 1, time_limit)
            .await
            .map_err(lookup_error)?;
        Ok(found.rows.pop().map(|row| (found.columns, row)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_limit_is_in_the_statement() {
        let sql =
            |flavor, millis: Option<u64>| select(flavor, "1", millis.map(Duration::from_millis));
        assert_eq!(sql(DriverKind::MySql, None), "SELECT 1");
        assert_eq!(sql(DriverKind::MariaDb, None), "SELECT 1");
        assert_eq!(
            sql(DriverKind::MySql, Some(10_000)),
            "SELECT /*+ MAX_EXECUTION_TIME(10000) */ 1"
        );
        assert_eq!(
            sql(DriverKind::MariaDb, Some(1_050)),
            "SET STATEMENT max_statement_time = 1.050 FOR SELECT 1"
        );
        // A 0 would switch the limit off.
        assert_eq!(
            sql(DriverKind::MySql, Some(0)),
            "SELECT /*+ MAX_EXECUTION_TIME(1) */ 1"
        );
    }
}
