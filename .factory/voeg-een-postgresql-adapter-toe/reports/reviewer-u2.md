Current verdict: **APPROVE** (round 2, pin `eb8b830`). I would merge this.

# Review: U2 PostgreSQL reading rules

# Round 1 (pin `aaf2b45`)

Verdict in round 1: **CHANGES_REQUESTED**. One blocker and one should-fix, both small and with the same cause.

- Factory: a08e169-dirty. Ticket: TICKET-2. Role: reviewer. Local mode.
- Baseline `dc623a6`, pin `aaf2b45` (5 commits, 3 files). Tested in my own clone.
- Findings: 1 blocker, 1 should-fix, 2 nits. One question for the architect.

## Blocker

### B1. `U&"…" UESCAPE '…' (…)` gets `set_config` past the read-only guard
`crates/datadam-core/src/domain/sql.rs:788-791`, `is_write_postgres`.

- **Input:** `SELECT U&"!0073et_config" UESCAPE '!' ('default_transaction_read_only','off',false)`.
  The same with `U&"set_config" UESCAPE '!' (…)` and with `pg_catalog.` in front.
- **What happens:** `is_write` says read, so a read-only connection runs it. The guard looks for a `(` directly
  after the name, but here `UESCAPE '!'` is in between.
- **Proof on PostgreSQL 17**, session with `default_transaction_read_only = on`: `SELECT wipe()` (a function
  that deletes from `t`) was refused; after the statement above the setting was `off`, and the same
  `SELECT wipe()` emptied the table. The guard lets both through as reads.
- **Should be:** a write. Spec 4.3 rule 4, and section 2 row 7: "The guard must refuse it."
- **Suggested change:** count a `U&"…"` followed by `(` **or by `UESCAPE`** as a write. I tried this: all four
  spellings are then writes and all 142 core unit tests still pass. Add the three inputs to
  `a_read_start_may_still_write`.

## Should-fix

### S1. `EXPLAIN (U&"\0061nalyze") DELETE FROM t` deletes everything without the no-WHERE warning
`crates/datadam-core/src/domain/sql.rs`, `explained` (the `analyze:` line).

- **What happens:** the option name is not recognised as `ANALYZE`, so `unbounded_writes` treats it as a plain
  `EXPLAIN`. PostgreSQL 17 ran the delete: 2 rows before, 0 after. The same with `UESCAPE '!'`.
- **Limit:** it still counts as a write, so read-only connections refuse it. Only the warning is missing.
- **Should be:** unbounded. Suggested: a `U&"…"` among the options counts as `ANALYZE`, as the guard already
  does for function names. Add a test.

## Nits (do not block)

- **N1.** `CREATE SUBSCRIPTION` is not `Standalone` (`transaction_effect_postgres`). PostgreSQL 17 refuses it in
  a transaction with its default options, so in manual commit it fails with the server's own clear error. The
  amended spec does not list it.
- **N2.** `sql.rs` is now about 2,000 lines, with two tokenizers and two sets of guards. Possible Divergent
  Change: the PostgreSQL half could become its own module later. Not for this round.

## For the architect: the list of writing functions is not enough

This follows the spec, so it is not a finding against dev-2. Built-in functions that run SQL from a string also
reach `set_config`, and the guard reads them as harmless:
- `SELECT query_to_xml($q$SELECT set_config('default_transaction_read_only','off',false)$q$,true,false,'')`
- `SELECT * FROM ts_stat($q$SELECT to_tsvector(set_config('default_transaction_read_only','off',false))$q$)`

PostgreSQL 17 ran both. After the first, `SHOW default_transaction_read_only` said `off`; I did not check the
setting after the second. The effect is that of B1.
`query_to_xml('DELETE FROM t', …)` itself is refused by the server.

Recommendation: add these functions to the list in the same round as B1. But a name list never closes this
fully, because a user's own function can call `set_config` too. If read-only has to hold, U3 can set
`default_transaction_read_only = on` again before each run on a read-only connection.

## What was checked

| Check | Result |
|---|---|
| `cargo test --workspace` | 313 passed, 0 failed |
| clippy `--workspace --all-targets`, `fmt --check` | clean; only the known `block v0.1.6` note |
| MySQL integration tests, MariaDB 10.11.10 (dev-2 had not run these) | 11/11 |
| MySQL reading, old code against new, 150,000 random scripts | identical |
| Splitter against real `psql` 17, 4,000 random scripts | 3,998 agree |
| 41 hand-written statements, guard verdict against what PostgreSQL 17 did | only the cases above, and `SELECT lo_create(0)`, which spec 4.3 does not list, slipped through |

- **The 2 splitter differences are harmless.** Both hold a letter glued to a number or parameter (`11e'\'`,
  `$1CREATE`). PostgreSQL 17 rejects those; the code deliberately reads them as servers up to 14 do.
- **Fuzz coverage:** 839 of the 4,000 scripts held at least one complete statement; the rest had no
  `;` that ends a statement, for example because it sat in a string or comment. `psql` agreed on those too.
- **No WHERE:** nested `WITH`, `SEARCH` and `CYCLE` clauses, `ONLY (t)`, `U&` table names and `CREATE TABLE AS`
  are all caught. `MERGE … THEN DELETE` gives no warning, as the spec has it.
- **Transactions:** I compared the 4.4 table and its amendment with the code and tests; every row is there. DDL
  joins a manual transaction, a second `BEGIN` keeps the count, and a failed statement leaves it open.
- **MySQL tests:** no existing test line was removed or changed.
- **Not tested:** servers older than 17, and the app by hand.

## Standards

No findings beyond N2. Rules live in core with unit tests, core gains no dependency, and the commits follow the
repo's style.

## Next round

I will re-check B1, S1 and the touched guards only. My containers and clones are removed; nothing was committed.

# Round 2 (delta `aaf2b45..eb8b830`)

Verdict: **APPROVE**. B1 and S1 are fixed. No new blockers or should-fixes, 1 new nit. The delta is one commit
in `domain/sql.rs` and `usecase/transaction.rs`.

## What was asked

| Item | Result |
|---|---|
| B1, `U&"…"` before `(` or `UESCAPE` | Fixed. All four spellings from round 1 are writes now. |
| S1, `U&"…"` among `EXPLAIN` options | Fixed. Both spellings now give the no-WHERE warning. |
| QA F2, E-string test that could not fail | Fixed. I made four mutations in that code; each one fails the test. |
| QA F4, `REINDEX (CONCURRENTLY false)` and `PREPARE transaction AS` | Fixed. 15 variants, among them quoted, repeated and `0`/`1` values: the verdict matches what PostgreSQL 17 accepts in a transaction, 15/15. |
| D2, `SET TRANSACTION` in manual commit | Correct, see below. |
| D1, seven function names | All seven are on the list and tested. I ran three on a read-only session (`pg_stat_reset`, `pg_create_restore_point`, `pg_switch_wal`) and the server allowed them. |

## `SET TRANSACTION` in manual commit

- Outside a transaction, PostgreSQL 17 only warns and ignores `SET TRANSACTION` and `SET SESSION TRANSACTION`.
  After `START TRANSACTION`, `SET SESSION TRANSACTION …` applied to that transaction only and left the session
  default alone. So beginning one for both is right.
- `SET SESSION CHARACTERISTICS` and `SET default_transaction_…` still run outside one, as decided.
- It does not count as a change, and auto commit and an already open transaction are unaffected.
- `SELECT 1; SET TRANSACTION ISOLATION LEVEL …` as one script now fails with "must be called before any query".
  That is what the server says for the same script after a `BEGIN`, and better than silently ignoring it.

## MySQL unchanged

150,000 random scripts read the same as before this task. `needs_transaction`, the only new step in
`begins_before`, was false for all of them. The MySQL integration tests pass 11/11 on MariaDB 10.11.10.
No MySQL test line changed.

## Checks

Workspace tests 315/315, clippy and fmt clean. On another 150,000 random scripts the PostgreSQL tokenizer and
splitter gave the same result as in round 1, and no write or no-WHERE verdict became weaker.
I did not repeat the `psql` comparison, since the delta does not touch the splitter.

## Nit (does not block)

- **N3.** Other statements also need a transaction: run on their own in manual commit, `SET LOCAL …` and
  `SET CONSTRAINTS …` are ignored with a warning, and `LOCK TABLE`, `DECLARE` and `SAVEPOINT` give the server's
  clear error. No data is at risk, and together with a write in one script they work. If wanted later:
  add them to `needs_transaction`.

## Still open elsewhere

`query_to_xml` still counts as a read, as decided. Read-only therefore depends on U3 setting
`default_transaction_read_only` again before each statement. That needs to be in place before U5 lets users
pick PostgreSQL.

My containers and clones are removed; nothing was committed.
