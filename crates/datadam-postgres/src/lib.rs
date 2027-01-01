//! PostgreSQL driver based on `tokio-postgres`.
//!
//! What the app calls a database is a schema here: a connection is to one
//! PostgreSQL database, and its schemas are what the navigator lists.

// Here and not in `Cargo.toml`: the tests share a file that has unsafe code.
#![forbid(unsafe_code)]

mod catalog;
mod ddl;
mod error;
mod run;
mod wire;

use std::error::Error;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use bytes::BytesMut;
use datadam_core::domain::{
    Cell, ColumnMeta, ConnectionConfig, Dialect, DriverKind, EditValue, FirstRows, ForeignKey,
    PeekRow, ReferringRows, ResultSet, RowEdit, RowKey, ServerInfo, TableColumn, TableInfo,
    TableProps, TableRelations, TableStructure,
};
use datadam_core::error::DbError;
use datadam_core::ports::{Connector, Database, RowSink, Session};
use deadpool::managed::{Manager, Metrics, Object, Pool, PoolError, RecycleResult};
use tokio_postgres::types::{Format, IsNull, ToSql, Type, to_sql_checked};

use crate::error::{NUL, db_error};
use crate::run::{Text, read_statement, run_sql};
use crate::wire::{CONNECT_TIMEOUT, PgClient, TxStatus};

const SQL: Dialect = Dialect::Postgres;
const POOL_SIZE: usize = 8;

/// Opens PostgreSQL connections.
pub struct PgConnector;

#[async_trait]
impl Connector for PgConnector {
    async fn connect(&self, cfg: &ConnectionConfig) -> Result<Arc<dyn Database>, DbError> {
        match cfg.driver {
            DriverKind::Postgres => Ok(Arc::new(PgDatabase::connect(cfg).await?)),
            DriverKind::MySql | DriverKind::MariaDb => Err(DbError::Other(format!(
                "The PostgreSQL adapter cannot open a {} connection",
                cfg.driver.label()
            ))),
        }
    }
}

/// Makes the pool's connections, and cleans one up before it is used again.
struct PgManager(ConnectionConfig);

impl Manager for PgManager {
    type Type = PgClient;
    type Error = DbError;

    async fn create(&self) -> Result<PgClient, DbError> {
        wire::connect(&self.0).await
    }

    async fn recycle(&self, client: &mut PgClient, _: &Metrics) -> RecycleResult<DbError> {
        if client.status().await? != TxStatus::Idle {
            client.batch("ROLLBACK").await?;
        }
        client.reset().await?;
        Ok(())
    }
}

struct PgDatabase {
    pool: Pool<PgManager>,
    /// For sessions, which open a connection of their own with the same
    /// settings (read-only mode included).
    cfg: ConnectionConfig,
    info: ServerInfo,
}

impl PgDatabase {
    async fn connect(cfg: &ConnectionConfig) -> Result<Self, DbError> {
        let pool = Pool::builder(PgManager(cfg.clone()))
            .max_size(POOL_SIZE)
            // A connection that does not answer is replaced.
            .recycle_timeout(Some(CONNECT_TIMEOUT))
            .runtime(deadpool::Runtime::Tokio1)
            .build()
            .map_err(|e| DbError::Other(e.to_string()))?;
        let mut db = Self {
            pool,
            cfg: cfg.clone(),
            info: ServerInfo {
                version: String::new(),
                flavor: DriverKind::Postgres,
            },
        };
        let version = db.client().await?.rows("SHOW server_version").await?;
        db.info.version = version.into_iter().flatten().flatten().collect();
        Ok(db)
    }

    async fn client(&self) -> Result<Object<PgManager>, DbError> {
        self.pool.get().await.map_err(|e| match e {
            PoolError::Backend(e) => e,
            PoolError::Closed => DbError::Unreachable("The connection is closed".into()),
            e => DbError::Unreachable(e.to_string()),
        })
    }

    /// Up to `limit` rows with this key. No `ORDER BY`: with a `LIMIT` it can
    /// make the server walk the primary key instead of using the index on the
    /// key's columns.
    async fn rows_with_key(
        &self,
        table: &str,
        key: &RowKey,
        limit: usize,
        text: Text,
        time_limit: Option<Duration>,
    ) -> Result<(Vec<ColumnMeta>, Vec<Vec<Cell>>), DbError> {
        let sql = format!(
            "SELECT * FROM {table} WHERE {} LIMIT {limit}",
            SQL.key_filter(key)
        );
        let client = self.client().await?;
        let read = async || read_statement(&client, &sql, limit, text, None).await;
        let (set, rows) = match time_limit {
            Some(time) => run::with_time_limit(&client, time, read).await,
            None => read().await,
        }?;
        Ok((set.columns, rows))
    }
}

#[async_trait]
impl Database for PgDatabase {
    fn server_info(&self) -> &ServerInfo {
        &self.info
    }

    async fn list_databases(&self) -> Result<Vec<String>, DbError> {
        catalog::schemas(&*self.client().await?).await
    }

    async fn list_tables(&self, database: &str) -> Result<Vec<TableInfo>, DbError> {
        catalog::tables(&*self.client().await?, database).await
    }

    async fn table_structure(
        &self,
        database: &str,
        table: &str,
    ) -> Result<TableStructure, DbError> {
        catalog::structure(&*self.client().await?, database, table).await
    }

    async fn execute(
        &self,
        sql: &str,
        database: Option<&str>,
        max_rows: usize,
    ) -> Result<Vec<ResultSet>, DbError> {
        run_sql(
            &*self.client().await?,
            sql,
            database,
            max_rows,
            &FirstRows::default(),
        )
        .await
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
        let table = SQL.table_ref(database, table);
        let (_, mut rows) = self
            .rows_with_key(&table, key, 2, Text::Whole, None)
            .await?;
        match (rows.pop(), rows.pop()) {
            (Some(row), None) => Ok(row),
            (None, _) => Err(DbError::NotFound(format!(
                "Row {} not found; it may have been deleted",
                key.label()
            ))),
            _ => Err(more_than_one(key)),
        }
    }

    async fn apply_edit(&self, edit: &RowEdit) -> Result<u64, DbError> {
        if let RowEdit::Update { set, .. } = edit
            && set.is_empty()
        {
            return Err(DbError::Other("Nothing to update".into()));
        }
        let client = self.client().await?;
        client.begin().await?;
        // Whatever is not committed here is rolled back.
        match change_one_row(&client, edit).await {
            Ok(count) => run::commit(&client).await.map(|()| count),
            Err(e) => {
                // The error says more than a failing rollback would, and the
                // pool cleans up or replaces the connection anyway.
                let _ = client.batch("ROLLBACK").await;
                Err(e)
            }
        }
    }

    async fn table_properties(&self, database: &str, table: &str) -> Result<TableProps, DbError> {
        catalog::properties(&*self.client().await?, database, table).await
    }

    async fn count_rows(&self, database: &str, table: &str) -> Result<u64, DbError> {
        let sql = format!("SELECT count(*) FROM {}", SQL.table_ref(database, table));
        let rows = self.client().await?.rows(&sql).await?;
        rows.into_iter()
            .flatten()
            .flatten()
            .next()
            .and_then(|n| n.parse().ok())
            .ok_or_else(|| DbError::Other("The server gave no row count".into()))
    }

    async fn foreign_keys(&self, database: &str) -> Result<Vec<ForeignKey>, DbError> {
        catalog::foreign_keys(&*self.client().await?, database).await
    }

    async fn columns(&self, database: &str) -> Result<Vec<TableColumn>, DbError> {
        catalog::table_columns(&*self.client().await?, database).await
    }

    async fn fetch_referenced(
        &self,
        database: &str,
        table: &str,
        key: &RowKey,
        time_limit: Option<Duration>,
    ) -> Result<Option<PeekRow>, DbError> {
        let table = SQL.table_ref(database, table);
        let (columns, mut rows) = self
            .rows_with_key(&table, key, 1, Text::Cut, time_limit)
            .await?;
        Ok(rows.pop().map(|row| (columns, row)))
    }

    async fn table_relations(
        &self,
        database: &str,
        table: &str,
        time_limit: Duration,
    ) -> Result<TableRelations, DbError> {
        let client = self.client().await?;
        run::with_time_limit(&client, time_limit, async || {
            catalog::relations(&client, database, table).await
        })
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
        let table = SQL.table_ref(database, table);
        // One more, to know whether there are more.
        let (columns, mut rows) = self
            .rows_with_key(&table, key, limit + 1, Text::Cut, Some(time_limit))
            .await?;
        let truncated = rows.len() > limit;
        rows.truncate(limit);
        Ok(ReferringRows {
            columns,
            rows,
            truncated,
        })
    }

    async fn close(&self) -> Result<(), DbError> {
        self.pool.close();
        Ok(())
    }

    async fn open_session(&self) -> Result<Arc<dyn Session>, DbError> {
        let client = wire::connect(&self.cfg).await?;
        Ok(Arc::new(PgSession {
            client: tokio::sync::Mutex::new(Some(client)),
            in_use: AtomicBool::new(false),
            cfg: self.cfg.clone(),
        }))
    }
}

fn more_than_one(key: &RowKey) -> DbError {
    DbError::Query(format!("More than one row matches {}", key.label()).into())
}

/// Runs an edit in the open transaction and returns the number of affected
/// rows. An UPDATE or DELETE that does not hit exactly one row is an error:
/// a primary key does not cover the tables that inherit from its table.
async fn change_one_row(client: &PgClient, edit: &RowEdit) -> Result<u64, DbError> {
    if let Some(column) = column_with_nul(edit) {
        return Err(DbError::Query(format!("{column}: {NUL}").into()));
    }
    let (sql, values) = SQL.edit_sql(edit);
    let params: Vec<TextParam> = values.into_iter().map(TextParam).collect();
    let count = client
        .driver()
        .execute_raw(sql.as_str(), &params)
        .await
        .map_err(db_error)?;
    let (database, table, key) = match edit {
        RowEdit::Insert { .. } => return Ok(count),
        RowEdit::Update {
            database,
            table,
            key,
            ..
        }
        | RowEdit::Delete {
            database,
            table,
            key,
        } => (database, table, key),
    };
    match count {
        1 => Ok(1),
        0 => {
            let sql = format!(
                "SELECT 1 FROM {} WHERE {} LIMIT 1",
                SQL.table_ref(database, table),
                SQL.key_filter(key)
            );
            Err(if client.rows(&sql).await?.is_empty() {
                DbError::NotFound(format!(
                    "Row {} not found; it may have been deleted or its key changed",
                    key.label()
                ))
            } else {
                let why = "a trigger, rule or row policy stopped the change";
                DbError::Query(format!("Row {} was not changed: {why}", key.label()).into())
            })
        }
        _ => Err(more_than_one(key)),
    }
}

/// The first column whose value or key holds a NUL character.
fn column_with_nul(edit: &RowEdit) -> Option<&str> {
    let (values, key): (&[_], &[_]) = match edit {
        RowEdit::Insert { values, .. } => (values, &[]),
        RowEdit::Update { set, key, .. } => (set, &key.0),
        RowEdit::Delete { key, .. } => (&[], &key.0),
    };
    let values = values.iter().filter_map(|(column, value)| match value {
        EditValue::Text(s) => Some((column, s)),
        EditValue::Null => None,
    });
    values
        .chain(key.iter().map(|(column, value)| (column, value)))
        .find(|(_, value)| value.contains('\0'))
        .map(|(column, _)| column.as_str())
}

/// A value the server converts from text to whatever type its column has.
#[derive(Debug)]
struct TextParam(EditValue);

impl ToSql for TextParam {
    fn to_sql(&self, _: &Type, out: &mut BytesMut) -> Result<IsNull, Box<dyn Error + Sync + Send>> {
        Ok(match &self.0 {
            EditValue::Null => IsNull::Yes,
            EditValue::Text(s) => {
                out.extend_from_slice(s.as_bytes());
                IsNull::No
            }
        })
    }

    fn accepts(_: &Type) -> bool {
        true
    }

    fn encode_format(&self, _: &Type) -> Format {
        Format::Text
    }

    to_sql_checked!();
}

/// A connection of its own for one SQL tab, outside the pool, so nothing
/// resets it between runs.
struct PgSession {
    client: tokio::sync::Mutex<Option<PgClient>>,
    /// Set while a call uses `client`. Still set when that is free: the call
    /// was dropped halfway, and its answer is still to come.
    in_use: AtomicBool,
    /// To end from outside what it runs.
    cfg: ConnectionConfig,
}

impl PgSession {
    async fn with_client<T>(
        &self,
        f: impl AsyncFnOnce(&PgClient) -> Result<T, DbError>,
    ) -> Result<T, DbError> {
        let guard = self.client.lock().await;
        let client = guard
            .as_ref()
            .filter(|_| !self.in_use.load(Ordering::Relaxed))
            .ok_or_else(|| DbError::Unreachable("The session is closed".into()))?;
        self.in_use.store(true, Ordering::Relaxed);
        let result = f(client).await;
        self.in_use.store(false, Ordering::Relaxed);
        result
    }
}

#[async_trait]
impl Session for PgSession {
    async fn run(
        &self,
        sql: &str,
        database: Option<&str>,
        max_rows: usize,
        first: &FirstRows,
    ) -> Result<Vec<ResultSet>, DbError> {
        self.with_client(async |c| run_sql(c, sql, database, max_rows, first).await)
            .await
    }

    async fn run_again(
        &self,
        sql: &str,
        database: Option<&str>,
        max_rows: usize,
    ) -> Result<Vec<ResultSet>, DbError> {
        self.with_client(async |c| run::run_again(c, sql, database, max_rows).await)
            .await
    }

    async fn read_all(
        &self,
        sql: &str,
        database: Option<&str>,
        sink: &mut dyn RowSink,
    ) -> Result<(), DbError> {
        self.with_client(async |c| run::read_all(c, sql, database, sink).await)
            .await
    }

    async fn begin(&self) -> Result<(), DbError> {
        self.with_client(async |c| c.begin().await).await
    }

    async fn commit(&self) -> Result<(), DbError> {
        self.with_client(async |c| run::commit(c).await).await
    }

    async fn rollback(&self) -> Result<(), DbError> {
        self.with_client(async |c| c.batch("ROLLBACK").await).await
    }

    async fn in_transaction(&self) -> Result<bool, DbError> {
        // A failed transaction is open until it is rolled back.
        self.with_client(async |c| Ok(c.status().await? != TxStatus::Idle))
            .await
    }

    async fn current_database(&self) -> Result<Option<String>, DbError> {
        self.with_client(async |c| {
            let rows = c.rows("SELECT pg_catalog.current_schema()").await?;
            Ok(rows.into_iter().flatten().next().flatten())
        })
        .await
    }

    async fn close(&self) -> Result<(), DbError> {
        let Some(client) = self.client.lock().await.take() else {
            return Ok(());
        };
        if self.in_use.load(Ordering::Relaxed) {
            // Who closes it may not wait that long, but it does go on.
            let _ = tokio::spawn(wire::give_up(client, self.cfg.clone())).await;
            return Ok(());
        }
        // The server rolls back on disconnect too; saying it first is clearer.
        let _ = client.batch("ROLLBACK").await;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn refuses_a_mysql_connection() {
        for driver in [DriverKind::MySql, DriverKind::MariaDb] {
            let cfg = ConnectionConfig::new(driver);
            let refused = PgConnector.connect(&cfg).await.err();
            assert!(matches!(refused, Some(DbError::Other(_))), "{refused:?}");
        }
    }
}
