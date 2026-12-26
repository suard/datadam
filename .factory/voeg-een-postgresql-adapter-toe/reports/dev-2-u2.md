# Report: dev-2, U2 PostgreSQL reading rules

Factory: a08e169-dirty. Ticket: TICKET-2. Branch `factory/voeg-een-postgresql-adapter-toe/u2`,
head `eb8b830c90d0e28e163bcedd5efe373a47a72cc4` (6 commits on U1's `dc623a6`, not pushed).

Checks (on the committed head): tests 315/315 (round 1: 313, U1: 277) · clippy `--workspace --all-targets` no lints · fmt ✓

The 315 include 11 MySQL integration tests that skip without a server; I did not run those against
one. Cargo's note about `block v0.1.6` was there before.

## Round 2: delta on `aaf2b45`

One commit, in `domain/sql.rs` and `usecase/transaction.rs`. Numbers follow `fixes-u2-round1.md`.

1. **B1 / F1:** `U&"…"` followed by `(` or `UESCAPE` is a write. The inputs of both reports are tests.
   So `SELECT U&"a" UESCAPE '!' FROM t` counts as a write too; that errs towards asking.
2. **S1 / F5:** a `U&"…"` among the `EXPLAIN` options counts as `ANALYZE`.
3. **F2:** the inputs go on after the string. I made QA's three mutations again: each one now fails
   `an_e_string_goes_on_after_a_newline`.
4. **F4:** `REINDEX (CONCURRENTLY false)` is `None`, also as `off`, `0` or in quotes. The last
   `CONCURRENTLY` option counts, as on PostgreSQL 17 *. `PREPARE transaction [(…)] AS …` is `None`.
5. **D2:** new `sql::needs_transaction`; `begins_before` asks it first. It does not count as a change.
   **Beyond the decision:** `SET SESSION TRANSACTION …` begins one too. PostgreSQL 17 treats it like
   `SET TRANSACTION`: a warning outside a transaction, and in one it sets only that one *.
6. **D1:** the seven function names. All exist on PostgreSQL 17 *.

`SET TRANSACTION …` is therefore no longer in `configures_transactions` for PostgreSQL. Its test row
moved to the "not" list: the one expectation from round 1 that changed. MySQL is unchanged.

## Done

- 4.1: PostgreSQL has its own tokenizer function. MySQL's is the old code, unchanged.
- 4.2: the splitter, with psql's nesting rules.
- 4.3: the guard table is one test, `guard_table`, row by row.
- 4.4: the effect table is one test, `transaction_table`. `usecase/transaction.rs` tests manual
  commit with DDL, with a `Standalone` statement first, a second `BEGIN` and failed statements.
- `usecase/run.rs` needed no code, only PostgreSQL tests.
- No existing MySQL test line changed. New tests are in separate `postgres_tests` modules.

## Decisions: stricter than the letter of the spec

None changes a row of the tables; all six are accepted in decisions.md. Those marked * I checked on PostgreSQL 17.

1. A `--` comment also ends at a carriage return *. Otherwise `--x\r; DELETE …` hides a statement.
2. `EXPLAIN ANALYSE` and `EXPLAIN ("analyze")` run the statement *, so they count as `ANALYZE`.
   `EXPLAIN (SELECT 1)` has no options *.
3. `U&"…"(` counts as a write: `U&"\0073et_config"(…)` calls `set_config` *.
4. `where` after `AS` or a dot is a name *, not a `WHERE`.
5. A verb counts only with what must follow it (`DELETE FROM`, `INSERT INTO`, `UPDATE x … SET`).
   So `WITH insert (a) AS (…) DELETE FROM t` is caught *, and
   `INSERT INTO rights (update, delete)` does not ask for a `WHERE`.
6. A number ends at its digits, so `SELECT 1INTO n` is a write. PostgreSQL 17 rejects it *; that
   servers up to 14 accept it is from memory, not tested.

## Amendments (decisions.md), in the fifth commit

- **`Standalone`** now also covers `CLUSTER` without a table (with or without `VERBOSE`),
  `ALTER DATABASE … SET TABLESPACE` and `ALTER TABLE … DETACH PARTITION … CONCURRENTLY`.
  PostgreSQL 17 refused all three inside a transaction *, so none is left out. It accepted
  `CLUSTER t USING i`, `ALTER DATABASE … SET work_mem` and a plain `DETACH PARTITION` there *;
  those stay `None`.
- **Plain `EXPLAIN`** never gives the no-WHERE warning, also for a CTE. It is still a write.
  `EXPLAIN (ANALYZE false)` counts as `ANALYZE`, so it can still warn.

## For the next units

- **U3:** `split_statements` keeps an unclosed `(` or function body together with what follows, and
  the guards may then call it a read. Preparing each statement first is what makes that safe.
- **U5 / README:** in manual commit, DDL waits for Commit.

## Remains

Nothing for this ticket. Not pushed. My test containers and the `postgres:17` image I pulled are removed.
