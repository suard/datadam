//! Running the user's SQL, one statement at a time. Preparing a statement
//! gives its column types and origins (and refuses more than one command);
//! running it with the simple protocol gives every value as text.

use std::collections::HashMap;
use std::pin::pin;
use std::time::{Duration, Instant};

use datadam_core::domain::sql::{self, TokenKind, TxEffect};
use datadam_core::domain::{
    Cell, ColumnMeta, ColumnOrigin, Dialect, DriverKind, FirstRows, ResultSet, ServerError,
};
use datadam_core::error::{DbError, OnlyOnce};
use datadam_core::ports::{IN_TRANSACTION, PART, RowSink};
use futures_util::StreamExt;
use tokio_postgres::types::{Kind, Type};
use tokio_postgres::{Column, SimpleQueryMessage, SimpleQueryRow};

use crate::error::db_error;
use crate::wire::{PgClient, TxStatus};

const SQL: Dialect = Dialect::Postgres;
const MAX_CELL_CHARS: usize = 10_000;

const COPY_REFUSED: &str = "COPY from STDIN or to STDOUT does not work here; export the result, or COPY to a file on \
     the server";
const ROLLED_BACK: &str = "An earlier statement failed, so the transaction was rolled back; \
                           nothing was committed";
const FAILED_HINT: &str = "The transaction can only be rolled back now.";

/// How much of a long text a cell keeps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Text {
    Whole,
    Cut,
}

/// Runs a script. `schema`, if given, is the only one searched; without one
/// the server's own path applies, or what the user made of it. Outside a
/// transaction every statement commits on its own.
pub async fn run_sql(
    client: &PgClient,
    script: &str,
    schema: Option<&str>,
    max_rows: usize,
    first: &FirstRows,
) -> Result<Vec<ResultSet>, DbError> {
    let schema = schema.filter(|s| !s.is_empty());
    client.status().await?;
    let mut path_is_set = false;
    let mut set_in_transaction = false;
    let mut sets = Vec::new();
    let mut first = Some(first);
    for range in sql::split_statements(SQL, script) {
        let before = script[..range.start].chars().count();
        let statement = &script[range];
        // A failed transaction refuses it, and only ROLLBACK is of use there.
        if !path_is_set && client.last_status() != TxStatus::Failed {
            path_is_set = client.choose_schema(schema).await?;
            set_in_transaction = client.last_status() == TxStatus::Open;
        }
        let words = top_level_words(statement);
        match run_one(client, statement, &words, max_rows, first).await {
            Ok(set) => {
                if !set.rows.is_empty() {
                    first = None;
                }
                sets.push(set);
            }
            Err(mut e) => {
                // The server only knows this statement.
                if let DbError::Query(ServerError { at: Some(at), .. }) = &mut e {
                    *at += before;
                }
                return Err(with_failed_hint(client, e).await);
            }
        }
        let words: Vec<&str> = words.iter().map(String::as_str).collect();
        let undone = match words[..] {
            // To a savepoint as well.
            ["ROLLBACK" | "ABORT", ..] => set_in_transaction,
            ["DISCARD" | "RESET", "ALL"] => true,
            _ => false,
        };
        path_is_set &= !undone;
    }
    Ok(sets)
}

/// `COMMIT`, unless the transaction failed: the server would roll it back
/// and report success.
pub async fn commit(client: &PgClient) -> Result<(), DbError> {
    if client.status().await? == TxStatus::Failed {
        return Err(roll_back_failed(client).await);
    }
    client.batch("COMMIT").await
}

/// Runs reads of our own that the server stops when a statement takes longer
/// than `limit`, waiting for a lock included. The limit holds for one
/// transaction; should its end not arrive, the pool rolls back before the
/// connection is used again.
pub async fn with_time_limit<T>(
    client: &PgClient,
    limit: Duration,
    reads: impl AsyncFnOnce() -> Result<T, DbError>,
) -> Result<T, DbError> {
    // 0 would mean no limit at all.
    let millis = limit.as_millis().clamp(1, i32::MAX as u128);
    client.begin().await?;
    client
        .batch(&format!("SET LOCAL statement_timeout = {millis}"))
        .await?;
    let start = Instant::now();
    let result = reads().await;
    let took = start.elapsed();
    // There is nothing to keep, and what was read stays good without it.
    let _ = client.batch("ROLLBACK").await;
    match result {
        // The server has one code for every cancelled statement, and its text
        // depends on its language.
        Err(DbError::TimedOut(m)) if took < limit => Err(DbError::Query(m.into())),
        result => result,
    }
}

async fn roll_back_failed(client: &PgClient) -> DbError {
    match client.batch("ROLLBACK").await {
        Ok(()) => DbError::Query(ROLLED_BACK.into()),
        Err(e) => e,
    }
}

/// Says what is left to do when a failed statement took its transaction
/// with it.
async fn with_failed_hint(client: &PgClient, e: DbError) -> DbError {
    match e {
        DbError::Query(mut e) if client.status().await == Ok(TxStatus::Failed) => {
            e.message += &format!("\n{FAILED_HINT}");
            DbError::Query(e)
        }
        DbError::TimedOut(m) if client.status().await == Ok(TxStatus::Failed) => {
            DbError::TimedOut(format!("{m}\n{FAILED_HINT}"))
        }
        e => e,
    }
}

async fn run_one(
    client: &PgClient,
    statement: &str,
    words: &[String],
    max_rows: usize,
    first: Option<&FirstRows>,
) -> Result<ResultSet, DbError> {
    if copies_with_client(words) {
        // The driver would wait for data forever and lose the connection.
        return Err(DbError::Query(COPY_REFUSED.into()));
    }
    if client.last_status() == TxStatus::Failed
        && sql::transaction_effect(SQL, statement) == TxEffect::Commit
    {
        return Err(roll_back_failed(client).await);
    }
    let start = Instant::now();
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    match words[..] {
        // Inside a transaction the server refuses this one itself.
        ["DISCARD", "ALL"] if client.last_status() == TxStatus::Idle => {
            client.reset().await?;
            client.batch("DISCARD PLANS").await?;
        }
        ["DEALLOCATE", "ALL"] | ["DEALLOCATE", "PREPARE", "ALL"]
            if client.last_status() != TxStatus::Failed =>
        {
            client.deallocate().await?;
        }
        ["RESET", "ALL"] => {
            let set = run_statement(client, statement, max_rows, Text::Cut, first).await?;
            client.apply_settings().await?;
            return Ok(set);
        }
        _ => return run_statement(client, statement, max_rows, Text::Cut, first).await,
    }
    Ok(ResultSet {
        elapsed: start.elapsed(),
        ..ResultSet::default()
    })
}

/// Runs a single statement as it is.
async fn run_statement(
    client: &PgClient,
    statement: &str,
    max_rows: usize,
    text: Text,
    first: Option<&FirstRows>,
) -> Result<ResultSet, DbError> {
    let (set, rows) = read_statement(client, statement, max_rows, text, first).await?;
    Ok(ResultSet {
        rows: rows.into(),
        ..set
    })
}

/// Runs a single statement as it is. Its rows come beside the result, for who
/// goes on with them.
pub async fn read_statement(
    client: &PgClient,
    statement: &str,
    max_rows: usize,
    text: Text,
    first: Option<&FirstRows>,
) -> Result<(ResultSet, Vec<Vec<Cell>>), DbError> {
    let start = Instant::now();
    client.restore_read_only().await?;
    let prepared = client.driver().prepare(statement).await.map_err(db_error)?;
    let columns = prepared.columns();
    // Before the statement runs: when this fails, nothing has happened yet.
    let origins = origins(client, columns).await?;
    let shapes: Vec<Shape> = columns.iter().map(|c| Shape::of(c.type_())).collect();

    let mut set = ResultSet {
        columns: columns
            .iter()
            .map(|c| ColumnMeta {
                name: c.name().into(),
                type_name: type_name(c.type_()),
                origin: origin_key(c).and_then(|k| origins.get(&k).cloned()),
            })
            .collect(),
        ..ResultSet::default()
    };
    let mut rows = Vec::new();
    let limited = limited(statement, max_rows).filter(|_| set.has_rows());
    let sent = limited.as_deref().unwrap_or(statement);
    let failed = |e| match limited {
        Some(_) => in_limited(db_error(e)),
        None => db_error(e),
    };
    let messages = client.driver().simple_query_raw(sent).await;
    let mut messages = pin!(messages.map_err(failed)?);
    while let Some(message) = messages.next().await {
        match message.map_err(failed)? {
            SimpleQueryMessage::Row(row) if rows.len() < max_rows => {
                rows.push(cells(&row, &shapes, text));
                if let Some(first) = first {
                    first.offer(start, &set.columns, &rows);
                }
            }
            SimpleQueryMessage::Row(_) => set.truncated = true,
            SimpleQueryMessage::CommandComplete(n) => set.affected_rows = n,
            _ => {}
        }
    }
    // The server counts the rows of a SELECT too.
    if set.has_rows() && !sql::is_write(SQL, statement) {
        set.affected_rows = 0;
    }
    set.elapsed = start.elapsed();
    Ok((set, rows))
}

/// Something changes in a read-only transaction.
const READ_ONLY_TRANSACTION: &str = "25006";

/// Runs a query for the second time, in a read-only transaction of its own.
/// That is rolled back, so what it did to the session is gone too.
pub async fn again<T>(
    client: &PgClient,
    schema: Option<&str>,
    read: impl AsyncFnOnce() -> Result<T, DbError>,
) -> Result<T, DbError> {
    if client.status().await? != TxStatus::Idle {
        return Err(DbError::Other(IN_TRANSACTION.into()));
    }
    // The first run left the path like this too.
    client
        .choose_schema(schema.filter(|s| !s.is_empty()))
        .await?;
    client.batch("START TRANSACTION READ ONLY").await?;
    let result = read().await;
    let ended = client.batch("ROLLBACK").await;
    match result {
        Err(DbError::Query(e)) if e.code.as_deref() == Some(READ_ONLY_TRANSACTION) => {
            Err(DbError::OnlyOnce(OnlyOnce::ChangesSomething))
        }
        result => {
            ended?;
            result
        }
    }
}

/// [`run_sql`] for a query that ran before, for more of its rows.
pub async fn run_again(
    client: &PgClient,
    script: &str,
    schema: Option<&str>,
    max_rows: usize,
) -> Result<Vec<ResultSet>, DbError> {
    let statement = only_statement(script);
    let set = again(client, schema, async || {
        run_statement(client, statement, max_rows, Text::Cut, None).await
    });
    Ok(vec![set.await?])
}

fn only_statement(script: &str) -> &str {
    let ranges = sql::split_statements(SQL, script);
    ranges.first().map_or(script, |r| &script[r.clone()])
}

/// All rows of one query that ran before, in parts.
pub async fn read_all(
    client: &PgClient,
    script: &str,
    schema: Option<&str>,
    sink: &mut dyn RowSink,
) -> Result<(), DbError> {
    let statement = only_statement(script);
    again(client, schema, async || {
        read_parts(client, statement, sink).await
    })
    .await
}

async fn read_parts(
    client: &PgClient,
    statement: &str,
    sink: &mut dyn RowSink,
) -> Result<(), DbError> {
    let prepared = client.driver().prepare(statement).await.map_err(db_error)?;
    let columns = prepared.columns();
    let shapes: Vec<Shape> = columns.iter().map(|c| Shape::of(c.type_())).collect();
    let columns: Vec<ColumnMeta> = columns
        .iter()
        .map(|c| ColumnMeta {
            name: c.name().into(),
            type_name: type_name(c.type_()),
            origin: None,
        })
        .collect();
    let mut send = |rows: Vec<Vec<Cell>>| {
        let part = ResultSet {
            columns: columns.clone(),
            rows: rows.into(),
            ..ResultSet::default()
        };
        sink.rows(&part).map_err(|e| DbError::Other(e.to_string()))
    };
    let mut rows = Vec::new();
    let messages = client.driver().simple_query_raw(statement).await;
    let mut messages = pin!(messages.map_err(db_error)?);
    while let Some(message) = messages.next().await {
        if let SimpleQueryMessage::Row(row) = message.map_err(db_error)? {
            rows.push(cells(&row, &shapes, Text::Whole));
            if rows.len() == PART {
                send(std::mem::take(&mut rows))?;
            }
        }
    }
    send(rows)
}

fn cells(row: &SimpleQueryRow, shapes: &[Shape], text: Text) -> Vec<Cell> {
    let shapes = shapes.iter().enumerate().take(row.len());
    shapes
        .map(|(i, shape)| match row.try_get(i) {
            Ok(v) => cell(v, *shape, text),
            Err(_) => not_utf8(),
        })
        .collect()
}

/// What comes before the statement when its rows are limited.
const LIMITED: &str = "SELECT * FROM (";

/// The statement with a limit on its rows, one more than are kept to know that
/// there are more. Otherwise the server sends all of them, and they have to be
/// read before the connection can do anything else. As a subquery it keeps
/// its order and a `LIMIT` of its own.
fn limited(statement: &str, max_rows: usize) -> Option<String> {
    sql::can_limit_rows(DriverKind::Postgres, statement).then(|| {
        let statement = statement.trim_end().trim_end_matches(';');
        let limit = max_rows.saturating_add(1);
        // The statement can end in a comment.
        format!("{LIMITED}{statement}\n) AS limited LIMIT {limit}")
    })
}

/// An error about [`limited`], as if the statement itself was sent. Nearly all
/// mistakes with a place come up before that, but a table can go in between.
fn in_limited(mut e: DbError) -> DbError {
    if let DbError::Query(ServerError { at: Some(at), .. }) = &mut e {
        *at = at.saturating_sub(LIMITED.len());
    }
    e
}

fn origin_key(c: &Column) -> Option<(u32, i16)> {
    Some((c.table_oid()?, c.column_id()?))
}

/// The table columns that result columns come straight from.
async fn origins(
    client: &PgClient,
    columns: &[Column],
) -> Result<HashMap<(u32, i16), ColumnOrigin>, DbError> {
    let mut tables: Vec<String> = columns
        .iter()
        .filter_map(origin_key)
        .map(|(table, _)| table.to_string())
        .collect();
    tables.sort();
    tables.dedup();
    if tables.is_empty() {
        return Ok(HashMap::new());
    }
    let rows = client
        .rows(&format!(
            "SELECT a.attrelid, a.attnum, n.nspname, c.relname, a.attname \
             FROM pg_catalog.pg_attribute a \
             JOIN pg_catalog.pg_class c ON c.oid = a.attrelid \
             JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace \
             WHERE a.attrelid IN ({})",
            tables.join(", ")
        ))
        .await?;
    Ok(rows
        .into_iter()
        .filter_map(|row| {
            let [table_oid, column_id, database, table, column] = row.try_into().ok()?;
            Some((
                (table_oid?.parse().ok()?, column_id?.parse().ok()?),
                ColumnOrigin {
                    database: database?,
                    table: table?,
                    column: column?,
                },
            ))
        })
        .collect())
}

/// `int4`, and `int4[]` for what the catalog calls `_int4`.
fn type_name(ty: &Type) -> String {
    match ty.kind() {
        Kind::Array(element) => format!("{}[]", element.name()),
        _ => ty.name().into(),
    }
}

/// How the text of a value becomes a cell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Shape {
    Bool,
    Bytes,
    Text,
}

impl Shape {
    fn of(ty: &Type) -> Self {
        // A domain's column already comes with its base type.
        match *ty {
            Type::BOOL => Self::Bool,
            Type::BYTEA => Self::Bytes,
            _ => Self::Text,
        }
    }
}

fn cell(value: Option<&str>, shape: Shape, text: Text) -> Cell {
    let Some(value) = value else {
        return Cell::Null;
    };
    match (shape, value) {
        (Shape::Bool, "t") => return Cell::Text("true".into()),
        (Shape::Bool, "f") => return Cell::Text("false".into()),
        // The session may have chosen the other form, which stays text.
        (Shape::Bytes, _) => {
            if let Some(hex) = value.strip_prefix("\\x") {
                return binary_cell(hex);
            }
        }
        _ => {}
    }
    match value.char_indices().nth(MAX_CELL_CHARS) {
        Some((end, _)) if text == Text::Cut => Cell::Text(format!("{}…", &value[..end])),
        _ => Cell::Text(value.into()),
    }
}

/// A binary cell in the form the MySQL adapter gives it.
fn binary_cell(hex: &str) -> Cell {
    const PREVIEW: usize = 32;
    let shown: String = hex.chars().take(2 * PREVIEW).collect();
    let more = if hex.len() > shown.len() { "…" } else { "" };
    Cell::Binary {
        len: hex.len() / 2,
        preview: format!("0x{}{more}", shown.to_ascii_uppercase()),
    }
}

/// Text that is not UTF-8, after a `SET client_encoding`. The driver
/// keeps the bytes to itself, so the length is not known either; the `…`
/// marks the value as cut off, which keeps it out of an export.
fn not_utf8() -> Cell {
    Cell::Binary {
        len: 0,
        preview: "not UTF-8…".into(),
    }
}

/// The words outside parentheses, upper-cased, without quoted names.
fn top_level_words(statement: &str) -> Vec<String> {
    let mut depth = 0usize;
    let mut words = Vec::new();
    for token in sql::tokenize(SQL, statement) {
        let text = &statement[token.range];
        match token.kind {
            TokenKind::Punct if text == "(" => depth += 1,
            TokenKind::Punct if text == ")" => depth = depth.saturating_sub(1),
            TokenKind::Keyword | TokenKind::Word if depth == 0 => {
                words.push(text.to_ascii_uppercase());
            }
            _ => {}
        }
    }
    words
}

fn copies_with_client(words: &[String]) -> bool {
    words.first().is_some_and(|w| w == "COPY")
        && words.windows(2).any(|w| {
            matches!(w[0].as_str(), "FROM" | "TO") && matches!(w[1].as_str(), "STDIN" | "STDOUT")
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mistake_in_a_limited_statement_is_where_the_user_wrote_it() {
        let statement = "SELECT id FROM gone";
        let sent = limited(statement, 10).unwrap();
        let error = |sql: &str| {
            DbError::Query(ServerError {
                at: sql.find("gone"),
                ..ServerError::default()
            })
        };
        assert_eq!(in_limited(error(&sent)), error(statement));
    }

    #[test]
    fn only_copies_with_the_client_are_found() {
        let copies = |s| copies_with_client(&top_level_words(s));
        for s in [
            "COPY t FROM STDIN",
            "copy s.t (a, b) from stdin with (format csv)",
            "COPY (SELECT * FROM t) TO STDOUT",
            "COPY t TO /* here */ STDOUT",
        ] {
            assert!(copies(s), "{s}");
        }
        for s in [
            "COPY t FROM '/tmp/stdin'",
            "COPY t TO PROGRAM 'cat > stdout'",
            "COPY (SELECT a FROM stdin) TO '/tmp/x'",
            "SELECT a FROM stdin",
        ] {
            assert!(!copies(s), "{s}");
        }
    }

    #[test]
    fn long_text_is_cut_only_for_the_grid() {
        let long = "é".repeat(MAX_CELL_CHARS + 1);
        let shown = |text| cell(Some(&long), Shape::Text, text).to_clipboard();
        assert_eq!(shown(Text::Whole), long);
        assert_eq!(shown(Text::Cut), "é".repeat(MAX_CELL_CHARS) + "…");
        let fits = "é".repeat(MAX_CELL_CHARS);
        let same = cell(Some(&fits), Shape::Text, Text::Cut).to_clipboard();
        assert_eq!(same, fits);
    }

    #[test]
    fn binary_values_show_their_first_bytes() {
        let show = |v: &str| match cell(Some(v), Shape::Bytes, Text::Cut) {
            Cell::Binary { len, preview } => (len, preview),
            other => panic!("{other:?}"),
        };
        assert_eq!(show("\\x"), (0, "0x".into()));
        assert_eq!(show("\\xdeadbeef"), (4, "0xDEADBEEF".into()));
        let all = "00".repeat(32);
        assert_eq!(show(&format!("\\x{all}")), (32, format!("0x{all}")));
        assert_eq!(show(&format!("\\x{all}ff")), (33, format!("0x{all}…")));
        // bytea_output = escape
        let escaped = cell(Some("abc"), Shape::Bytes, Text::Cut);
        assert!(matches!(escaped, Cell::Text(s) if s == "abc"));
    }
}
