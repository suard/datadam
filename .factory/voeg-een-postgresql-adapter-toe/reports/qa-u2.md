# QA: U2 PostgreSQL reading rules (round 1)

Verdict: **PASS_WITH_FINDINGS**. All five acceptance boxes hold. Fix F1 before a user can reach PostgreSQL (U5).

- Factory: a08e169-dirty. Ticket: TICKET-2. Role: qa. Local mode.
- Pin `aaf2b4558182f90986572f1fbd7c535f6476f921`, in my own clone. Baseline for MySQL: `dc623a6`.
- Servers: PostgreSQL 17.12 and MariaDB 11.4.5, own containers.
- Findings: 1 should-fix in the code (F1), 1 should-fix in the tests (F2), 3 minor (F3 to F5). One spec gap for the architect (D1).
- Human-eyes items pending: 0.

## Acceptance boxes

| Box | Result | Evidence |
|---|---|---|
| Tokenizer and splitter follow 4.1 and 4.2, each rule with a test | Holds; one test cannot fail (F2) | Fuzz against the server, own cases, mutations |
| Every row of 4.3 is a test with that verdict | Holds | All 25 rows are in `guard_table`. I also ran them myself, on the code and on the server |
| Every row of 4.4 is a test, plus manual commit with DDL and with `Standalone` first | Holds | `transaction_table`, `ddl_begins_a_transaction`, `a_standalone_statement_first_begins_none`; 102 statements against the server |
| MySQL behaviour and assertions unchanged | Holds | No test line removed or changed; 1,720,000 random texts give the same MySQL result on `dc623a6` and the pin |
| Workspace tests and clippy green | Holds | Below |

## Checks

| Check | Result |
|---|---|
| `cargo test --workspace` | 313 passed, 0 failed, 0 ignored |
| `cargo test -p datadam-mysql` against MariaDB 11.4.5 | 14/14, of which 11 integration, none skipped |
| `cargo clippy --workspace --all-targets -- -D warnings` | clean; only the known `block v0.1.6` note |
| `cargo fmt --all --check` | clean |

In the workspace run the 11 integration tests skip themselves and count as passed; the MariaDB row is their real run.

## Findings

### F1. should-fix: `U&"…" UESCAPE '…'` gets past the read-only guard

`crates/datadam-core/src/domain/sql.rs:789-791`. The guard flags a `U&"…"` name only when `(` follows it directly.
PostgreSQL allows `UESCAPE '!'` in between.

    SELECT U&"set!005fconfig" UESCAPE '!' ('default_transaction_read_only','off',false)

- Happens: `is_write` is false, so a read-only connection runs it. On a session with
  `default_transaction_read_only=on` the server ran it, and a `CREATE TABLE` after it succeeded.
- Should: a write, like the same call without `UESCAPE`. The same goes for `nextval` and the other listed functions.
- Nobody types this by accident; it is a deliberate way around the guard.
- Suggestion: count `U&"…"` followed by `UESCAPE`, a string and `(` as a call too.

### F2. should-fix: a test that cannot fail

`sql.rs:1528-1536`, "Not without a newline, past a block comment, or past another token". Each input ends in `'b\'`,
which is the same last token whether the backslash escapes or not.

- Shown by three mutations, each of which left all tests green: dropping the newline condition, and no longer ending
  the `E` string at a block comment or at another token.
- The code itself is right: the server and the splitter agree on
  `SELECT E'a'⏎,'b\'; DELETE FROM t; --'` (two statements).
- Suggestion: let the inputs go on after the string, for example `E'a'⏎,'b\' c`, and expect the word `c`.

### F3. minor: three more statements are refused in a transaction

`sql.rs:1080-1112`. The server answers 25001 inside a transaction, but the effect is `None`:

| Statement | In manual commit |
|---|---|
| `CREATE SUBSCRIPTION …` (allowed with `connect=false`) | a transaction is started, so it always fails |
| `REINDEX TABLE pt`, `REINDEX INDEX pi` on a partitioned table or index | the same |
| `CLUSTER pt USING pi` on a partitioned table | fails only if a transaction is already open |

It fails safely, and auto commit is the way out. The last two cannot be seen in the text, so a README line fits better there.

### F4. nit: the other way round

- `REINDEX (CONCURRENTLY false) TABLE t` counts as `Standalone`; the server allows it in a transaction.
- `PREPARE transaction AS SELECT 1` (a prepared statement named `transaction`) counts as `Commit`; the transaction stays
  open. The server's own status corrects the open/closed state, but the count of changes restarts.

### F5. nit: `EXPLAIN (U&"\0061nalyze") DELETE FROM t`

`sql.rs:886`. The server runs the DELETE. The guard says write, but gives no no-WHERE warning.

## About the spec, not this unit

**D1, for the architect: `query_to_xml` also switches read-only off.**

    SELECT query_to_xml('SELECT set_config(''default_transaction_read_only'',''off'',false)', true, true, '')

The guard calls it a read, as the function list in 4.3 says. The server ran it on a read-only session, and a
`CREATE TABLE` after it succeeded. That is the hole section 2, row 7, wants closed. Adding `query_to_xml`,
`query_to_xmlschema` and `query_to_xml_and_xmlschema` to the list closes it; I tested only the first.

These also run on a read-only session and count as reads: `pg_create_physical_replication_slot`,
`pg_drop_replication_slot`, `pg_switch_wal`, `pg_create_restore_point`, `pg_logical_emit_message`, `pg_stat_reset`.
They change the server, not tables.

**D2: `SET TRANSACTION …; DELETE …` in manual commit.** As 4.4 asks, no transaction is started. On PostgreSQL the `SET`
then only gives a warning and does nothing, and the DELETE commits at once. MySQL has the same rule, but there the `SET`
does apply to the next transaction. Worth a README line, or start the transaction for this form.

## Test plan and what was run

1. **Splitter, random.** 684,000 random texts of quotes, dollar tags, comments, escapes and `;`; 20,365 parsed on the
   server, 19,098 of them as more than one command. Number of statements and each piece compared: no real difference.
   Two hits were my script's: `SELECT *` without a table gives a syntax code for a non-syntax error.
2. **Splitter, function bodies and rules.** 20 scripts against the server and psql. 16 agree, or the server rejects the
   script. Four differ, all from psql's own rule, which the spec chose: a function named `begin` (2), and `AS end` or
   `AS case` in a `BEGIN ATOMIC` body. In each, one of the pieces is refused by the server, so the script stops.
3. **Guards.** The 25 table rows and 95 statements of my own, each on a fresh schema: did data, sequences, tables or settings
   change, and were all rows hit? Every row that differs from the verdict is F1, F5, D1 or accepted by the spec
   (function bodies, `DO`, `EXECUTE`, `MERGE`, `TRUNCATE`, `WHERE true`), except `lo_create`, which the server refuses on a read-only
   session.
4. **Transactions.** 102 statements inside an open transaction: refused, ended or still open. Differences: F3, F4, and `… AND CHAIN`,
   which ends one transaction and opens the next; the server's status covers it.
   `SET transaction_isolation` and `START TRANSACTION ISOLATION LEVEL …` were refused only because my test had already run a statement.
5. **Highlighting line by line.** 39.9 million random texts against whole-text reading. All 1,371 differences contain an `E'`
   string; the four I looked at are the accepted limit of 4.1.
6. **Do the tests notice?** 26 mutations of the rules: 22 caught. Three survivors are F2. The fourth removes `MERGE` from the
   guard's word list, which changes nothing, because `MERGE` always comes with `INTO`.

Not tested: PostgreSQL 14 and older (`1INTO`, dev-2's reading 6), and anything through the app, which has no PostgreSQL yet.

My containers (`dd-qa-postgres`, `dd-qa-mariadb`) and clones are removed.
