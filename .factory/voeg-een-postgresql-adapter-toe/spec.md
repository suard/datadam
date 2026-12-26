# Spec: PostgreSQL adapter next to datadam-mysql

- Author: architect. Rev. 1, `autonomous`. Factory: a08e169-dirty.
- Input: `alignment.md` (validated; amendments in section 2).
- Evidence: "proven" means seen in a throwaway prototype on PostgreSQL 17 with
  tokio-postgres 0.7.19. Anything not marked that way is design.

## 1. Problem and approach

Datadam speaks only MySQL. The README recipe (adapter crate, `DriverKind` variant,
connector) is not enough: core's SQL text, tokenizer, guards and transaction rules, and the
row editor's inputs, all assume MySQL.

Approach: a `Dialect` value in core that every SQL-text and SQL-reading function takes
explicitly, a new crate `datadam-postgres` behind the existing ports, and a small connector
in the app that picks by `cfg.driver`. **The port traits do not change.**

In scope: parity with MySQL today (alignment Q8). Out: query cancel, SSH, Unix sockets,
several databases per connection, routines, LISTEN/NOTIFY, showing server notices, COPY
from/to the client, client certificates, editing `bytea`, a timestamptz picker.

## 2. Alignment answers, validated

| # | Verdict |
|---|---|
| 1 schemas as `database` | Kept, **amended**. `Action::OpenSql` (`app/actions.rs:72`) falls back to `cfg.database` as the tab's schema. For PostgreSQL that is a database name, so it would set a search_path that does not exist. New `ConnectionConfig::default_schema()` fixes it. |
| 2 dialect value | Kept. No default dialect and no wrapper that assumes MySQL. |
| 3 dialect-aware tokenizer | Kept, **extended**: nested comments, `E''` continuation, `BEGIN ATOMIC` bodies, `;` in parentheses, quoted function names. |
| 4 tokio-postgres | Kept, **constrained**: the simple protocol gives text but no types or origins; prepared statements give those but binary values. Both are needed (section 5). |
| 5 composite connector | Kept. |
| 6 transactions | Kept, **amended**: the driver discards the server's transaction status, and `COMMIT` of a failed transaction reports success while rolling back. Section 5.4. |
| 7 read-only on the server | Kept, **amended**: `SELECT set_config('default_transaction_read_only','off',false)` looks like a read and switches it off (proven, also as `"set_config"(…)`). The guard must refuse it. |
| 9 MySQL assertions unchanged | Kept. Section 7 says how, given that signatures change. |

## 3. Dialect seam in core

### 3.1 `domain/dialect.rs`

```rust
#[derive(Clone, Copy, Debug, PartialEq, Eq)]   // deliberately no Default
pub enum Dialect { MySql, Postgres }

impl DriverKind { pub fn dialect(self) -> Dialect }   // MySql, MariaDb => MySql

impl Dialect {
    pub fn quote_ident(self, ident: &str) -> String;
    pub fn table_ref(self, database: &str, table: &str) -> String;
    pub fn literal(self, v: &EditValue) -> String;
    /// A whole binary value from its `0x…` preview.
    pub fn binary_literal(self, preview: &str) -> String;
    pub fn key_parts(self, key: &RowKey) -> (String, Vec<EditValue>);
    pub fn key_filter(self, key: &RowKey) -> String;
    pub fn edit_sql(self, edit: &RowEdit) -> (String, Vec<EditValue>);
    pub fn preview_sql(self, edit: &RowEdit) -> String;
}
```

| | MySql (byte-identical to today) | Postgres |
|---|---|---|
| identifier | `` `a``b` `` | `"a""b"` |
| literal | `'…'` with backslash escapes | `'…'` with `''`; if it holds a backslash: `E'…'` with `\\` and `''`. Newlines and tabs stay as they are. |
| binary | `0xDEAD` | `'\xDEAD'::bytea` |
| parameter | `?` | `$1`, `$2`, … counted over the whole statement; in an UPDATE the SET values come first |
| UPDATE / DELETE | `… LIMIT 1` | no LIMIT; the adapter guarantees one row (5.3) |
| INSERT without values | `() VALUES ()` | `INSERT INTO t DEFAULT VALUES` |

- The PostgreSQL literal is safe with `standard_conforming_strings` on or off. The adapter
  **executes** `key_filter`, so for Postgres this is an injection boundary, not only display:
  test quotes, backslashes and both together.
- Build `edit_sql` and `preview_sql` from one private function that takes "how to write a
  value". The current scan for `?` in finished SQL does not carry over to `$n`.

### 3.2 `domain/sql.rs`, `usecase/`, model

Dialect is the first argument of the free functions; other arguments and results stay:
`tokenize`, `tokenize_line`, `split_statements`, `statement_at`, `is_write`,
`write_statements`, `unbounded_writes`, `changes_data`, `configures_transactions`,
`transaction_effect`, `decide_run`, `check_table_select`.

```rust
// usecase/transaction.rs
pub fn begins_before(&self, dialect: Dialect, commit: CommitMode, mode: ConnectionMode,
                     script: &str) -> bool;             // was needs_begin
pub struct RunOutcome<'a> { pub dialect: Dialect, /* rest as now */ }
// usecase/rows.rs
impl FieldSpec {
    pub fn for_column(dialect: Dialect, c: &ColumnInfo) -> Self;   // was from_column
    pub fn bool_text(&self, on: bool) -> &'static str;
}
// domain
pub struct IndexInfo { /* … */ pub primary: bool }
pub struct Options { /* export */ pub dialect: Dialect }
impl ConnectionConfig { pub fn default_schema(&self) -> Option<String> }  // Postgres: None
```

`IndexInfo.primary` replaces the test `name == "PRIMARY"` in `rows::key_columns`; in
PostgreSQL the index is called `users_pkey`, and showing another name would be a lie.
MySQL sets it to `name == "PRIMARY"`.

`LexState` drops `Copy` and gains `NestedComment(u32)` (depth 2 and up; `BlockComment` stays
depth 1), `EscapeQuoted` (inside `E'…'`) and `DollarQuoted(String)` (the tag).

### 3.3 Call sites

The app gets `App::dialect(conn) -> Dialect` next to `App::mode` (`app/connections.rs`), from
the saved config. A config that is gone gives `MySql`: nothing can run on it then.

| Call site | Change |
|---|---|
| `app/grid.rs:187`, `app/peek.rs:68`, `app/exporting.rs:101`, `ui/mod.rs:710` | the dialect's method |
| `app/exporting.rs` `` "`result`" `` | `dialect.quote_ident("result")` |
| `app/grid.rs:127`, `ui/export_dialog.rs` | `Options.dialect`; the dialog keeps the dialect |
| `domain/export.rs` `sql_insert` | `literal`, `quote_ident`, `binary_literal`; the empty binary stays `''` |
| `ui/row_editor.rs:462` | `RowEditor` keeps a dialect, set by a builder like `with_caution` |
| `app/state.rs:271` | `FieldSpec::for_column` |
| `app/query.rs` | `sql_to_run`, `decide_run`, `begins_before` |
| `app/transactions.rs:143` | `RunOutcome.dialect` |
| `app/actions.rs:72` | `default_schema()` |
| `ui/highlight.rs`, `ui/tabs.rs` (2×) | `Settings = Dialect`; `update` stores it and restarts at line 0 |
| `worker.rs` `SelectTable` | `c.server_info().flavor.dialect()` |
| `core/testing.rs` | `FakeSession` uses its database's flavor; add `FakeDatabase::with_flavor` |
| `datadam-mysql` | `Dialect::MySql` everywhere; `connect` refuses `DriverKind::Postgres` with `DbError::Other` |

## 4. PostgreSQL reading rules

### 4.1 Tokenizer

- `--` starts a comment without a following space. `#`, `` ` `` and `@` are punctuation.
- `/* */` nests. `/*! */` is a plain comment.
- `'…'`: only `''` escapes. `E'…'` (the word is exactly `e`/`E`, directly before the quote):
  backslash escapes too. If an `E` string is followed by whitespace **with a newline**
  (`--` comments allowed in between) and another `'`, that part is an escape string as well
  (proven).
- `"…"` is a `QuotedIdent`; only `""` escapes. `U&'…'` and `U&"…"` follow the plain rules.
- `$tag$ … $tag$` is one `String`; the tag is empty or an identifier without `$`. A `$` inside
  a word (`a$b$c`) opens nothing; `$1` opens nothing.
- Keywords: add a Postgres list for highlighting (`RETURNING`, `ILIKE`, `SERIAL`, …). The MySQL
  list and its order test stay.
- Accepted limit: highlighting does not carry `E` string continuation to the next line. The
  guards tokenize whole text and do.

### 4.2 Splitter

A `;` ends a statement only outside parentheses (`CREATE RULE … DO (a; b)`) and outside a
`BEGIN ATOMIC` body: in a statement starting `CREATE [OR REPLACE] FUNCTION|PROCEDURE`,
`BEGIN` adds a level, `CASE` adds one when already inside, `END` removes one (psql's rule).

Safety net: the adapter prepares each statement first, and the server refuses to prepare
more than one command. Splitting too little therefore runs nothing (proven with
`… WHERE (1; DROP TABLE t`). Splitting too much has no such net, so the dollar-quote and
string tests are the important ones.

### 4.3 Guards

`is_write`, for Postgres:
1. Reads start with `SELECT`, `WITH`, `VALUES`, `TABLE`, `SHOW`, `EXPLAIN`, `FETCH` or `(`.
   Everything else is a write.
2. `EXPLAIN`: strip the options (`(…)`, or the words `ANALYZE`, `VERBOSE`), then judge the
   statement being explained. So a plain `EXPLAIN DELETE` still counts as a write, as in MySQL.
3. A read start is still a write if it holds, at any depth, the word `DELETE`, `MERGE`, `INTO`,
   `INSERT` not followed by `(`, or `UPDATE` not preceded by `FOR` or `FOR NO KEY`.
4. Or if it calls, bare or as a quoted identifier: `set_config`, `nextval`, `setval`,
   `pg_terminate_backend`, `pg_cancel_backend`, `pg_reload_conf`.

`unbounded_writes`: strip `EXPLAIN` only when it has `ANALYZE`. Then the main statement **and
every parenthesised group that starts with `UPDATE`, `DELETE` or `WITH`** needs a `WHERE` at
its own depth when its verb is `UPDATE` or `DELETE`.

| Statement | write | no WHERE |
|---|---|---|
| `SELECT $$ ; DELETE FROM t $$` | no | no |
| `SELECT $a$ $$ ; $a$; DELETE FROM t` | 2nd | 2nd |
| `SELECT 'a\'; DELETE FROM t; --'` (string ends at `\'`) | 2nd | 2nd |
| `SELECT E'a\'; DELETE FROM t; --'` | no | no |
| `SELECT E'a'⏎'b\'; DELETE FROM t; --'` | no | no |
| `SELECT 1 /* /* */ ; DELETE FROM t */` | no | no |
| `DELETE FROM t --WHERE id = 1` | yes | yes |
| `DELETE FROM t # WHERE id = 1` | yes | no (`#` is an operator; the server rejects it) |
| `WITH d AS (DELETE FROM t RETURNING *) SELECT * FROM d` | yes | **yes** |
| `WITH d AS (DELETE FROM t WHERE id=1 RETURNING *) SELECT * FROM d` | yes | no |
| `WITH d AS (DELETE FROM t RETURNING *) INSERT INTO a SELECT * FROM d WHERE x` | yes | **yes** |
| `SELECT * INTO n FROM t` | yes | no |
| `EXPLAIN ANALYZE DELETE FROM t`, `EXPLAIN (ANALYZE, BUFFERS) UPDATE t SET a=1` | yes | **yes** |
| `EXPLAIN DELETE FROM t` | yes | no |
| `EXPLAIN ANALYZE SELECT 1` | no | no |
| `EXPLAIN ANALYZE CREATE TABLE n AS SELECT 1` | yes | no |
| `SELECT … FOR UPDATE`, `… FOR NO KEY UPDATE` | no | no |
| `SELECT "set_config"('default_transaction_read_only','off',false)` | yes | no |
| `INSERT INTO t VALUES (1) ON CONFLICT (id) DO UPDATE SET a = 1` | yes | no |
| `UPDATE t SET a = u.b FROM u` | yes | yes |
| `DO $$ BEGIN DELETE FROM t; END $$` | yes | no (body is not read) |
| `SELECT my_writing_function()` | no | no (the server refuses table writes in read-only mode) |
| `SELECT 1 AS delete` | yes | no (fail-safe; quote the alias) |

### 4.4 Transactions

`TxEffect` gains `Standalone`: PostgreSQL refuses it inside a transaction.

| Statement | Effect |
|---|---|
| `BEGIN`, `START TRANSACTION` | `Begin` |
| `COMMIT`, `END`, `PREPARE TRANSACTION` | `Commit` |
| `ROLLBACK`, `ABORT` (not `… TO`) | `Rollback` |
| `COMMIT PREPARED`, `ROLLBACK PREPARED`, `VACUUM`, `ALTER SYSTEM`, `CREATE`/`DROP DATABASE` or `TABLESPACE`, `CREATE`/`DROP INDEX CONCURRENTLY`, `REINDEX … CONCURRENTLY`, `REINDEX DATABASE`/`SYSTEM`/`SCHEMA`, `DISCARD ALL` | `Standalone` |
| everything else, **other DDL included** | `None` |

- Never `ImplicitCommit`: DDL is transactional and commits nothing.
- `changes_data`: also true for `MERGE`, `TRUNCATE`, `COPY`, `DO`, `CREATE`, `ALTER`, `DROP`,
  `GRANT`, `REVOKE`, `COMMENT`, `REFRESH`, `REINDEX`, `IMPORT`, `REASSIGN`, `SECURITY`, unless the
  effect is `Standalone`. So in manual commit, DDL opens a transaction and can be rolled back.
  This differs visibly from MySQL; the README says so.
- `begins_before`: a `Standalone` statement first means no transaction, as DDL does for MySQL.
- `Begin` while one is open changes nothing (the server only warns): no notice, keep the count.
- `configures_transactions`: `SET` with the word `TRANSACTION`, or a name that starts with
  `DEFAULT_TRANSACTION_`.
- A failed statement leaves the transaction open but unusable. The state stays "open", so
  Commit and Rollback stay on screen; the adapter's error says what to do (5.4).

## 5. Adapter `datadam-postgres`

Dependencies: `tokio-postgres` 0.7, `tokio-postgres-rustls` 0.14, `rustls` 0.23 (ring, std,
tls12, no defaults), `webpki-roots` 1, `deadpool` 0.13 (`managed`, `rt_tokio_1`, no defaults),
`futures-util`, `bytes`, and the workspace's `tokio` (add `net`), `anyhow`, `async-trait`. The
prototype's tree contained no aws-lc.

Files: `lib.rs` (connector and port impls), `wire.rs` (connecting, TLS, status), `run.rs`
(scripts and cells), `catalog.rs` (catalog queries), `ddl.rs` (DDL text), `error.rs`.
Only `PgConnector` is public.

### 5.1 Connecting and the transaction status (`wire.rs`)

One `connect(&ConnectionConfig) -> PgClient`, used by both pool and sessions, 10 s timeout:
`TcpStream::connect`, then `Config::connect_raw`.

- Startup options: `datestyle=ISO`, `bytea_output=hex`, `standard_conforming_strings=on`, and
  for read-only connections `default_transaction_read_only=on`. `RESET ALL` returns to these
  (proven). `application_name=datadam`.
- **Status.** tokio-postgres drops the status byte of `ReadyForQuery`. Wrap the stream in an
  `AsyncRead`/`AsyncWrite` that follows message framing and stores the byte (`I` idle, `T` open,
  `E` failed) in an `Arc<AtomicU8>`. Without TLS wrap the `TcpStream`; with TLS wrap the
  decrypted stream through a small `TlsConnect` that passes `channel_binding` on. Both proven.
- The byte is only settled after a complete answer. After an **error** the client can see the
  error before the byte (seen in the prototype). `PgClient::status()` therefore always does
  `check_connection()` (an empty query, allowed in a failed transaction) and then reads it.
- TLS: `SslMode::Require`, webpki roots, never a fallback to plain text. "Accept invalid" uses a
  verifier that accepts any certificate but still checks the handshake signatures. Use
  `ClientConfig::builder()`: `ring::default_provider()` is deprecated and would warn.

### 5.2 Running SQL (`run.rs`)

`run_sql(client, sql, database, max_rows, truncate) -> Vec<ResultSet>`, one statement at a
time from `sql::split_statements(Dialect::Postgres, …)`:

1. Refuse `COPY` with `STDIN` or `STDOUT` before sending: with this driver it breaks the
   connection (proven).
2. If the effect is `Commit` and the status is `E`: send `ROLLBACK` and return an error (5.4).
3. `prepare(stmt)`: column names, types, `table_oid` and `column_id`. The same syntax errors as
   running it, and the one-statement check of 4.2.
4. `simple_query_raw(stmt)`: values as text for every type (proven for 19 types, enum, domain,
   composite, array and range among them). Keep `max_rows`, drain the rest, set `truncated`.
5. Resolve origins with one `pg_attribute`/`pg_class`/`pg_namespace` query per result set.
   A view's column has the view as its origin.

- Each statement commits on its own outside a transaction, as with MySQL. Sending the script
  whole would make it one transaction and break `VACUUM` and `CREATE DATABASE`.
- `database` runs `SET search_path TO "schema"` first, unless the status is `E` (it would fail
  and block the user's `ROLLBACK`). `SET` is undone by a rollback (proven), so set it again when
  a statement ends a transaction. **Only the chosen schema, without `public`**: otherwise
  `DELETE FROM users` could silently hit `public.users`. With no schema chosen the server's
  own path applies.
- Cells: `bool` becomes `true`/`false`; `bytea` text starting with `\x` becomes `Cell::Binary` in
  the MySQL adapter's preview form (`0xDEADBEEF`, cut after 32 bytes); a value that is not UTF-8
  becomes `Cell::Binary`; the rest is text, cut at 10,000 characters.
- `affected_rows`: the command's count, but 0 for a statement that returns rows and is not a
  write. `last_insert_id`: `None`.
- `DISCARD ALL` and `DEALLOCATE ALL` also drop the driver's own prepared statements, after
  which custom types fail with 26000; `clear_type_cache()` does not repair that (proven). When
  idle, replace `DISCARD ALL` with the pool's clean-up below plus `DISCARD PLANS`. Replace the
  `DEALLOCATE` part in both with one `DEALLOCATE` per name in `pg_prepared_statements` where
  `from_sql`.

### 5.3 `Database` methods

Pool: a `deadpool` manager of at most 8. On reuse: `status()`; `ROLLBACK` unless `I`; then
`CLOSE ALL; SET SESSION AUTHORIZATION DEFAULT; RESET ALL; UNLISTEN *;
SELECT pg_advisory_unlock_all(); DISCARD TEMP; DISCARD SEQUENCES`. Proven: settings and an open
transaction do not leak, and a killed connection is replaced.

| Method | PostgreSQL |
|---|---|
| `server_info` | `SHOW server_version`, flavor `Postgres` |
| `list_databases` | `pg_namespace` without `pg_toast*`, `pg_temp_*`, `pg_toast_temp_*`, with `USAGE` |
| `list_tables` | `pg_class`, relkind `r p f` = Table, `v m` = View, `v` in `pg_catalog`/`information_schema` = SystemView. Estimate `reltuples` (−1 = none), engine = access method |
| `table_structure` | `pg_attribute` with `format_type` and `pg_get_expr`; `key = "PRI"` for primary key columns; `extra` is `auto_increment` for identity and for a `nextval(` default, `generated` for generated columns. Indexes from `pg_index`, key columns only (no `INCLUDE`), raw names, expressions through `pg_get_indexdef(oid, n, true)`; `primary = indisprimary` |
| `execute` | `run_sql` on a pooled client |
| `select_table_sql` | as MySQL, with `table_ref` |
| `fetch_row` | `run_sql` of `SELECT * … WHERE {key_filter} LIMIT 2`, uncut; 0 rows `NotFound`, 2 is an error |
| `fetch_referenced` | the same with `LIMIT 1`, cut; none is `None` |
| `apply_edit` | below |
| `table_properties` | `pg_table_size`, `pg_indexes_size`, estimate, comment, access method, next value from the owned sequence. `None` for row format, collation, dates, average row; all sizes `None` for views |
| `count_rows` | `SELECT count(*)` |
| `foreign_keys` | `pg_constraint` `contype = 'f'`, `unnest(conkey, confkey) WITH ORDINALITY` |
| `close` | close the pool |
| `open_session` | `wire::connect`, outside the pool |

Every catalog function and table is written with `pg_catalog.`. The queries for columns,
indexes, foreign keys, sizes and schemas were run on 17, composite keys, expression indexes
and `INCLUDE` among them.

**`apply_edit`**: `edit_sql` with parameters whose `ToSql` accepts every type and whose
`encode_format` is `Format::Text`, so the server converts text to the column's type (proven for
numeric, bool, timestamptz, jsonb, enum, domain, composite, array, uuid, interval and NULL).
Run it in a transaction and look at the count:

- 1: commit. A commit error (deferred constraint) is the result.
- More than 1: roll back, "More than one row matches". This is real: a parent table's primary
  key does not cover inheriting tables, and an UPDATE hit 2 rows (proven).
- 0 for UPDATE or DELETE: row gone gives `NotFound`; row still there gives `Query`, "a trigger,
  rule or row policy stopped the change".
- INSERT: commit and return the count.

**DDL** (`ddl.rs`, a pure function over catalog data, with unit tests):
- Tables: `CREATE [UNLOGGED|FOREIGN] TABLE` with columns (type, collation when not the default,
  default, identity, generated, not null), constraints from `pg_get_constraintdef`,
  `INHERITS`, `PARTITION BY`, `PARTITION OF … FOR VALUES`; then non-constraint indexes from
  `pg_get_indexdef` and `COMMENT ON`.
- Views: `CREATE [MATERIALIZED] VIEW … AS` plus `pg_get_viewdef`.
- First line: `-- Rebuilt from the catalog. Owner, grants, triggers, policies and storage
  options are not included.`

### 5.4 `Session` and errors

- `begin`: `START TRANSACTION`. `rollback`: `ROLLBACK`.
- `commit`: with status `E`, send `ROLLBACK` and return `Query("An earlier statement failed, so
  the transaction was rolled back; nothing was committed")`. A bare `COMMIT` there reports
  success (proven). `Transaction::after_end(false, Some(false))` already reads this as rolled back.
- `in_transaction`: `status() != I`; a failed transaction counts as open.
- When a statement fails and the status is `E` afterwards, append: "The transaction can only be
  rolled back now."
- `close`: `ROLLBACK`, then drop the client.

Errors: class 28 and, while connecting, 42501 are `AccessDenied`; class 08, 57P01, 57P02,
57P03 and a closed client are `Unreachable`; other server errors are `Query`; while connecting,
the rest is `Unreachable`, as in MySQL. tokio-postgres displays only "db error": build the
message from `as_db_error()` (message, then detail and hint), otherwise from the source chain.

## 6. App

- `DriverKind::Postgres`: label "PostgreSQL", port 5432, new `default_user()` (`root` /
  `postgres`). It joins `ALL` only in U5.
- Dialog: switching the type replaces port and user **only if they still hold the old type's
  default**. Database placeholder for PostgreSQL: "(same as user)". An empty database is left
  out, and the server then uses the user name.
- Toolbar label "Schema:" instead of "Database:" for PostgreSQL.
- Row editor inputs for Postgres, on the `format_type` text:

| Type | Input |
|---|---|
| ends in `[]` | text |
| `boolean` | checkbox, `true`/`false`; MySQL keeps `1`/`0` |
| `date`, `time[(n)] without time zone`, `timestamp[(n)] without time zone` | picker |
| `… with time zone` | text: the picker cannot read an offset and would drop it |
| `bytea` | binary, read-only |
| `text`, `json`, `jsonb`, `xml` | multi-line |

  Match whole type names. MySQL's `contains("point")` would lock an enum called `checkpoint`.
- `app::connector::DriverConnector { mysql: Arc<dyn Connector>, postgres: Arc<dyn Connector> }`
  implements `Connector` and matches on `cfg.driver`. Only `main.rs` names the adapters.

## 7. Tests

- **MySQL assertions stay as they are.** Where a signature gained a dialect, the test module
  defines a local function with the old name (it shadows the glob import) that passes
  `Dialect::MySql`; for methods, a `#[cfg(test)]` method with the old name. Fixture structs may
  gain fields. Expected values and inputs do not change, and no such shim exists outside tests.
- Core: every row of the tables in 4.3 and 4.4, the splitter cases, literals.
- `crates/datadam-postgres/tests/postgres_integration.rs`, skipped unless
  `DATADAM_TEST_PG_PORT` is set; also `_HOST`, `_USER`, `_PASSWORD`, `_DATABASE`. Each test uses
  its own schema, so they run in parallel. Mirror the MySQL list and add: failed transaction
  (statement, commit, rollback, chosen schema), two rows hit through inheritance, `set_config`,
  COPY refusal, `DISCARD ALL` followed by an enum, bytea, a pool that leaks nothing.
- TLS: `DATADAM_TEST_PG_TLS=1` when the server has a self-signed certificate: strict refuses,
  accept-invalid connects.
- App: UI tests with `FakeDatabase::with_flavor(Postgres)`.
- Run the crates' suites and clippy side by side. For the integration tests start your own
  container on `127.0.0.1`, with a free port.

## 8. Decomposition

```
U1 ──┬── U2 (core rules) ───┐
     ├── U3 (adapter) ──────┼── U5 (wiring, docs, end to end)
     └── U4 (dialog, rows) ─┘
```

| Unit | Contents | Owns | Seam |
|---|---|---|---|
| **U1 Dialect seam** | 3.1 complete for both dialects; 3.2 signatures and types; all call sites of 3.3; `DriverKind::Postgres` (not in `ALL`) with its label, port and `default_user()`; `default_schema()`; `TxEffect::Standalone`. The Postgres arms in `sql.rs` and `FieldSpec::for_column` still follow MySQL. | the workspace, briefly | mechanics: `suite` |
| **U2 PostgreSQL reading rules** | section 4 | `core/domain/sql.rs`, `core/usecase/{run,transaction}.rs` | user-visible, safety: `full` |
| **U3 Adapter** | section 5 and its integration tests | `crates/datadam-postgres`, root `Cargo.toml` | user-visible: `full` |
| **U4 Dialog and row editor** | section 6 except `DriverConnector` | `core/usecase/rows.rs`, `ui/{connection_dialog,row_editor,tabs}.rs` | user-visible: `full` |
| **U5 Wiring** | `DriverConnector`, `main.rs`, `DriverKind::ALL`, welcome text, README, ARCHITECTURE.md | those files | user-visible: `full`, against a real server |

U1 goes first and alone; section 3 is its contract. Then U2, U3 and U4 share no files. U3
compiles and mostly passes on U1 alone; its tests with dollar quotes, `E''` strings,
`COMMIT` in a failed transaction and `set_config` need U2, so run them after both have landed
and do not weaken them to pass earlier. Until U5 a user cannot reach PostgreSQL.

## 9. Known limits and follow-ups

- **Downgrading loses connections.** `FileConfigStore::load` returns an empty list when it meets
  an unknown driver, and the next save overwrites the file. An older Datadam build will do that
  to a config holding a PostgreSQL connection. New code cannot repair old builds. Separate
  ticket: keep a copy of a file that could not be read.
- A user who runs `SET standard_conforming_strings = off` in a tab makes the guards misread
  plain strings with backslashes. `SET` itself counts as a write, so not on a read-only connection.
- A procedure that commits by itself fails in manual commit; use auto commit.
- With a schema chosen, extension functions in `public` need `public.` in front.

Two-way doors, and how to go back: only the chosen schema in the search_path (add `public` in
one line), the status wrapper (replace by a `SAVEPOINT` probe behind `PgClient::status`),
deadpool (hidden behind the crate). No one-way door needs a human decision.
