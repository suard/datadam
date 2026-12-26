# QA: U3 PostgreSQL adapter + milestone M1

**Verdict: PASS_WITH_FINDINGS on `5bda0b9`.** No blocking findings: 1 medium, 2 minor.

- Blueprint: a08e169-dirty. Branch `factory/voeg-een-postgresql-adapter-toe/u3`.
- Started on `13cf5a4`, went on with `cfee95e`, finished on `5bda0b9`. Unless noted, every result below is from `5bda0b9`.
- PostgreSQL 17.12 with TLS (self-signed certificate), and PgBouncer 1.26.1 (session pooling, `ignore_startup_parameters=options`).
- Human-eyes items pending: 0 new. M1 has no UI.

## Checks

| Check | Result |
|---|---|
| Workspace tests, no server | 358 passed, 0 failed |
| `datadam-postgres` tests on PostgreSQL 17 with TLS | 43 passed (13 unit, 30 integration), none skipped |
| The same through PgBouncer | 13/13 unit, 29/30 integration. Only `errors_say_what_went_wrong` fails: the wrong-password case that decisions.md accepts |
| clippy `--workspace --all-targets -D warnings`, fmt | clean |
| **Merged with `main` (da74c54, holds U4)**, in my own clone | no conflicts; 372 passed with the PostgreSQL port set; clippy clean |

## Acceptance boxes (TICKET-3)

| Box | Result |
|---|---|
| Methods follow 5.3/5.4, only `PgConnector` public | pass for all I ran; `lib.rs:34` is the only `pub` item there |
| An edit commits only when exactly one row was hit | pass (test with inheritance; a gone row gives `NotFound`) |
| `COMMIT` in a failed transaction is an error | pass (tests and random run) |
| Read-only refused by the server too | pass |
| Read-only stays after the default is switched off | pass, in pool, session and transaction, also through PgBouncer |
| Integration tests pass with TLS, skip without the port | pass |
| Tests that needed U2 pass | pass |
| `binary_literal` gives `E'\\xDEAD'::bytea` | pass (unit and export tests) |
| NUL gives a readable error | pass (test) |
| No port trait changed, workspace and clippy green | pass |

## Findings

### F1 (medium): waiting for a lock has no limit and can take the whole pool

- **Where:** `crates/datadam-postgres/src/lib.rs:99` (`client`, no wait limit) and `wire.rs:262` (`driver_config`, no `lock_timeout`).
- **Input:** manual commit, run `ALTER TABLE t ADD c int` in a SQL tab and do not commit. Then open the data or the properties of `t`.
- **What happens:** both wait for as long as the tab stays open (still waiting when I stopped after 4 s). With 8 such calls the pool is full, and `list_databases` waits too, so the navigator stops for every table. A grid edit of a row that an open tab has changed waits in the same way. After Commit or Rollback in the tab everything goes on, and nothing is lost.
- **Expected:** a clear error after some time, for example `lock_timeout` on pool connections only (not on SQL tabs) and a limit on waiting for the pool. At least a README line in U5.
- **Why it is not blocking:** the spec does not mention it, no data is at risk, and the user can end it. It can happen in normal use, because DDL now stays open in manual commit.

### F2 (minor): a frozen server costs 10 s for every idle connection

- **Where:** `lib.rs:82`, `recycle_timeout`. The pool tries its idle connections one after the other.
- **Input:** 3 idle connections, then a server that no longer answers (`docker pause`); call `list_databases`.
- **What happens:** `No answer from the server within 10 s` appears after **40 s**. With 8 idle connections it would be about 90 s (calculated, not measured).
- **Expected:** an error after about 10 s, as the message says. A stopped server does give its error at once.

### F3 (minor): rows with a composite type or `regclass` as key cannot be fetched

- **Where:** `crates/datadam-core/src/domain/dialect.rs:68`, `key_filter`: the value has no cast to the column's type.
- **Input:** a table with a key column of type `regclass`, value `pg_class`; or a composite type.
- **What happens:** `invalid input syntax for type oid: "pg_class"`, or `input of anonymous composite types is not implemented`. An error, no damage.
- **Expected:** the row is found. Rare; fine to leave.

## Notes, no action needed

- `COMMIT AND CHAIN` in a failed transaction gives the error and rolls back, but starts no new transaction. The app shows this correctly.
- With a schema chosen, a typed `RESET ALL` gives the server's own path for the rest of that run; after `DISCARD ALL` the chosen schema still applies. The next run uses the chosen schema in both cases.
- A schema named `$user` cannot be chosen: PostgreSQL gives that name a special meaning, even in quotes.
- A `NOT VALID` check is valid after the DDL is run on an empty schema. PostgreSQL does that itself in `CREATE TABLE`; our DDL text is right.
- `BEGIN READ WRITE; DELETE …; COMMIT` writes on a read-only connection at adapter level. The guard refuses it, as decided.

## What I tested

All through the ports, with the app's own transaction code. The server's state was read over a second connection.

- **Navigator, structure, DDL:** 20 tables and views (inheritance, partitions in two levels, generated columns, exclusion, deferrable and `NOT VALID` constraints, expression indexes, comments, foreign table, recursive and materialized view, odd names). The DDL of every one runs on an empty schema. A `pg_dump` of the original and the rebuilt schema differs only in the `NOT VALID` above. Sizes, row counts and foreign keys equal the server's. A user with few rights does not see schemas without access.
- **Viewer and row edits:** 88 column types, each shown, fetched, edited, set to NULL, inserted and deleted. All right except F3. `json`, `xml`, `point`, `polygon` and `jsonpath` have no `=` in PostgreSQL, so they cannot be keys. Limits, long text, composite keys, peek of a missing row and foreign key errors are right.
- **Sessions and manual commit:** 15,864 random runs in a tab next to a plain connection doing the same (4,423 more through PgBouncer). Open or not, success or error, and the tables as others see them: **0 differences**.
- **Chosen schema (delta):** 40,000 random steps against a model, with savepoints, `SET LOCAL`, failed transactions, `RESET ALL` and `DISCARD ALL`, half of them read-only, and the same again through PgBouncer: **0 differences**. Also 15 schema names that need care, a path set for the database, and an isolation level as the first statement.
- **Read-only:** 21 attempts to write, in pool, session and transaction, direct and through PgBouncer. Only the noted one changed anything, and the guard refuses that one.
- **Server goes away:** connection killed while idle and while running, server stopped, restarted and frozen; TLS on, and off except for the freeze. A commit on a killed session is `Unreachable` and nothing is committed. The pool recovers by itself after a restart.
- **Connecting:** wrong password, no such database, strict TLS with a self-signed certificate, unknown host and closed port each give a clear error.
- **TLS fallback test (delta):** with `SslMode::Prefer` put in, the test fails and shows the startup message leaking. It guards what it should.

## Not tested

- PostgreSQL versions other than 17, PgBouncer with transaction pooling, a certificate from a real authority.
- The app's screens with PostgreSQL (M2).
- The delta for a pooler that drops every startup option: only through dev-1's own test, which passes. My PgBouncer ignores `options` only.

## Cleanup

- Removed: containers `dd-qa-postgres`, `dd-qa-postgres-fixed`, `dd-qa-bouncer`, my clones and build folders. The removals of the containers did not include their anonymous data volumes.
- **Left behind: container `dd-qa-postgres-gone`**, stopped by me before the message to leave it arrived. Its removal was refused, so a person has to do it.
- Nothing changed in the repo or in a developer's worktree.
