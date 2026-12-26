# Review: U1 dialect seam (round 1)

Verdict: **APPROVE**. I would merge this.

- Factory: a08e169-dirty. Ticket: TICKET-1. Role: reviewer. Local mode.
- Baseline `630a4d6`, pin `dc623a6` (4 commits, 30 files). Worktree was clean and still at the pin afterwards.
- Findings: 0 blockers, 0 should-fix, 2 nits, plus one request for U2.

## Checks

Run on a separate clone at the pin, in parallel, each with its own target directory.

| Check | Result |
|---|---|
| `cargo test --workspace` | 277 passed, 0 failed (the 11 MySQL integration tests skip here) |
| `cargo test -p datadam-mysql` against MariaDB 10.11.10 | 14/14, of which 11 integration |
| `cargo clippy --workspace --all-targets` | no lints; only the known `block v0.1.6` future-incompatibility note |
| `cargo fmt --all --check` | clean |

The repo has no CI config; ARCHITECTURE.md asks for tests and clippy. I ran the whole workspace, not a
subset, because the diff touches every crate except `datadam-infra`.
Not run: MySQL 8 and MariaDB 11 servers, the keychain test, and the app by hand.

## What was weighed most

**MySQL output byte-identical: holds.** I compared the old `dialect.rs` and `sql.rs` with the new code
on random input full of quotes, backslashes, backticks, `?`, `$1`, NUL and comment marks:
- 200,000 rounds of quoting, literals, key parts and filters, edit SQL and preview: no difference.
- 200,000 scripts through the tokenizer, line states, splitter, guards and transaction rules: no difference.

**No existing expected value or input changed: holds.** The only line removed from existing tests is
the `ExportDialog::new` call in a helper, which gained the dialect. Old-name shims exist only in test modules.

**PostgreSQL injection boundary: holds.** I ran 8,000 generated `key_filter` conditions on PostgreSQL 17,
half with `standard_conforming_strings` on and half off. Column names and values mixed quotes, backslashes,
`--`, `;`, `$$`, `E`, newlines and non-ASCII. Each had to match its own row and not a decoy: 8,000/8,000.
NUL was left out; decisions.md gives it to U3.

**Call sites that forget the dialect: none found.** I checked every row of spec 3.3 and searched the
non-test code for `Dialect::MySql`, `DriverKind::`, hand-written quoting and `"PRIMARY"`. What remains is
`App::dialect` for a removed config (in the spec), the MySQL adapter's own constant, and the
`RowEditor::new` start value (already decided, U4).
Saving a connection with another type disconnects it, so a live connection does not keep running under the
new dialect.

## Standards

No blockers or should-fixes. ARCHITECTURE.md's invariants hold: core gains no dependency, ports are
unchanged, no adapter is named outside `main.rs`.

Commit messages are not in Conventional Commits form and have no `Refs:`. Not a finding: dev-rules.md asks
for the style of `git log`, and these follow it.

### Nit 1: two PostgreSQL call sites have no test
`crates/datadam/src/ui/mod.rs:710` ("SELECT in SQL editor") and `crates/datadam/src/app/exporting.rs`
(the `result` name for a SQL tab export). I hard-coded MySQL in both and the app's tests stayed green.
The code is correct. Suggested: one assertion for each in `tests/dialect_app.rs`.

### Nit 2: the dialect is stored twice in the row editor
`RowEditor.dialect` and `FieldSpec.dialect` can disagree. The constructor change planned for U4 is the
moment to make sure both come from one value.

## Spec

Sections 3.1 to 3.3, the U1 row of section 8 and the MySQL rule of section 7 are implemented. No scope creep
beyond the accepted `FieldSpec.dialect`. `Postgres` is not in `ALL`, and the MySQL connector refuses it.
The `binary_literal` form differs from the amended rule, as decided: U3 changes it.

## Request for U2

The guards' call sites cannot be tested yet, because PostgreSQL still reads as MySQL. I hard-coded MySQL in
`decide_run`, `sql_to_run` and `begins_before` (`app/query.rs`), `RunOutcome` (`app/transactions.rs`) and
`check_table_select` (`worker.rs`): all tests stayed green, as expected in U1. Once U2 lands this matters,
since a wrong dialect there would bypass the read-only guard. TICKET-2 asks only for core tests. Please add
to U2 or U5 a test per call site, through the app or worker with a PostgreSQL connection, for example
`SELECT 'a\'; DELETE FROM t; --'` (a write in PostgreSQL, a read in MySQL) and
`WITH d AS (DELETE FROM t RETURNING *) SELECT * FROM d` (no WHERE).

## Merge danger

Two-way door: no stored format changes for existing connections, and users cannot pick PostgreSQL yet.
The reach is wide (every SQL path of the app), but the MySQL comparison above covers that.

My two containers are removed. Nothing was committed or pushed.
