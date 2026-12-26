# Alignment: PostgreSQL adapter next to datadam-mysql

Factory: a08e169-dirty
Author: orchestrator. All answers are `autonomous` recommendations; the
architect validates them against the repo and may amend them (say so in the spec).

Project rule (`.factory/rules.md`): **never push**. GitHub mode: off, local landing.

## Facts found

- The README names the recipe: adapter crate + `DriverKind` variant + connector in
  `main.rs`. That is not the whole job. Core assumes MySQL in more places:
  - `domain/dialect.rs`: backticks, `?` marks, `UPDATE/DELETE … LIMIT 1`,
    `INSERT … () VALUES ()`, backslash escapes in literals.
  - its callers outside the adapter: `domain/export.rs`, `app/grid.rs:187`,
    `app/peek.rs:68`, `app/exporting.rs:101`, `ui/mod.rs:710`, `ui/row_editor.rs:462`.
  - `domain/sql.rs`: `#` comments, backslash escapes, backticks, `/*! */`,
    implicit-commit list. It drives highlighting, statement splitting, the read-only
    and no-WHERE guards and `usecase/transaction.rs`.
  - `usecase/rows.rs`: input kinds from MySQL column types; `ui/date_picker.rs`: text forms.
  - `ConnectionConfig::new`: user `root`; `default_port`: 3306.
- `Ports.connector` is a single `Arc<dyn Connector>`.
- Docker is available, and the image `postgres:17-alpine` is on this machine.

## Q&A

1. **What does the port's `database` mean for PostgreSQL?** A connection is bound to
   one database. Options: (a) schemas of the connected database, (b) databases, with a
   connection each. **Choice: (a).** `list_databases` returns schemas; `execute`'s
   `database` sets `search_path`. Fits every port method, including cross-schema foreign
   keys. Reverse: later add a level to the navigator.
2. **How does SQL text vary per server?** Options: branch at call sites, a method on
   `Database`, a dialect value in core. **Choice: a dialect value in core**, derived
   from `DriverKind`; the UI needs it without I/O. MySQL output stays byte-identical.
3. **Does the tokenizer become dialect-aware in this task?** **Yes.** With the MySQL
   rules, `$$ … $$` bodies split wrongly and `'a\'` swallows what follows, so the
   read-only and no-WHERE guards could misjudge a write. That is a safety issue, not polish.
4. **Driver crate?** **`tokio-postgres`** with rustls on ring, as the MySQL adapter has.
   Open for the architect: result cells as text for every type *and* column type/origin
   metadata, multi-statement scripts, pooling.
5. **Choosing the adapter?** `Connector` stays as it is; a small composite wired in
   `main.rs` picks by `cfg.driver`. Adapters do not know each other.
6. **Transactions?** `in_transaction` must follow the server, as for MySQL. PostgreSQL
   has transactional DDL and an aborted-transaction state; both must be handled.
7. **Read-only mode?** Also enforced by the server: `default_transaction_read_only = on`.
8. **Scope?** Parity with what the app does on MySQL today: connect/TLS, navigator,
   structure and DDL, data viewer, row edits, foreign key peek, SQL tabs with
   transactions, export. Out: cancelling queries, SSH, switching database inside a
   connection, routines, LISTEN/NOTIFY, `COPY` streaming.
9. **Acceptance?** Existing tests pass with their MySQL assertions unchanged; the new
   adapter has integration tests that skip unless their own environment variables are
   set, and that pass on PostgreSQL 17; workspace tests and clippy are green.

## Decision: dispatch the architect

Several subsystems and open design questions (2, 3, 4, 6): the brief requires it.
