# Guard against UPDATE and DELETE without WHERE — design

## Intent

An `UPDATE` or `DELETE` without a `WHERE` changes or removes every row of its
table, and is usually a mistake (a forgotten line, running only the first line
of a statement). Datadam warns before such a statement runs and lets the user
confirm, on every connection.

## Goals

- Before running SQL from the SQL editor, detect `UPDATE` and `DELETE`
  statements that have no `WHERE` of their own, including multi-table forms
  (`UPDATE t1 JOIN t2 ON … SET …`, `DELETE t1 FROM t1 JOIN t2 ON …`) and
  statements after a CTE (`WITH x AS (…) DELETE …`).
- Show a warning that names those statements; the user can cancel or
  "Run anyway".
- Applies on every connection: normal, cautious (and read-only, which already
  refuses every write before this check matters).

## Non-goals

- `TRUNCATE`, `DROP` and other statements that always hit a whole table: out
  of scope (my call; the cautious mode already covers them).
- No setting to switch the guard off.
- Row edits from the data viewer: unaffected, they always carry a primary-key
  `WHERE` and do not go through `decide_run`.
- No full SQL parser.

## Approaches

- **A. Extend the run rule in core, detect with our own tokenizer — chosen.**
  The rule stays in one tested place (`decide_run`), no new dependency; the
  tokenizer already drives `is_write` and statement splitting.
- B. Same place, detect with the `sqlparser` crate: exact, but a new core
  dependency, and MySQL syntax it cannot parse needs a fallback anyway.
- C. Check only in the app before `decide_run`: breaks ARCHITECTURE.md
  invariant 4 and needs extra logic to avoid two dialogs on cautious
  connections.

## Decided

- **What counts as "no WHERE":** the statement is an `UPDATE` or `DELETE` and
  has no `WHERE` keyword outside parentheses. A `WHERE` in a subquery, a
  string, a quoted identifier or a comment does not count.
- **What kind of statement it is** comes from its leading keyword at
  parenthesis depth 0, after an optional `WITH` clause. So these are *not*
  flagged: `INSERT … ON DUPLICATE KEY UPDATE …`, `SELECT … FOR UPDATE`,
  `REPLACE …`, `SELECT` with a subquery.
- **`LIMIT` does not make it safe:** `DELETE FROM t LIMIT 10` is still
  flagged (it removes arbitrary rows). `ORDER BY … LIMIT` likewise.
- **Warn and confirm, then run anyway.** Cancel leaves nothing sent.
- **One dialog on cautious connections:** the usual confirmation plus the
  missing-WHERE warning.
- **Read-only:** unchanged; the refusal wins.

## Shape (for the builder)

- `datadam_core::domain::sql::unbounded_writes(sql: &str) -> Vec<&str>`: the
  statements in `sql` (as `write_statements` splits them) that are `UPDATE` or
  `DELETE` without a top-level `WHERE`.
- `RunDecision::Confirm` gains `unbounded: Vec<String>`:
  - normal connection, unbounded statements present →
    `Confirm { writes: unbounded.clone(), unbounded }`;
  - cautious connection with writes →
    `Confirm { writes: all writes, unbounded }` (`unbounded` may be empty);
  - normal connection without unbounded statements → `Run` as today.
- `PendingRun` carries `unbounded`. The existing confirm dialog
  (`ui::confirm_run`): when `unbounded` is not empty, the title becomes
  "Change every row?" and a caution note says that these statements have no
  WHERE and change or delete every row in their table, listing them (same
  truncation as the write list). The rest of the dialog stays as it is.

## Tests (minimum)

`unbounded_writes` flags: `UPDATE t SET a = 1`, `delete from t`,
`DELETE FROM t LIMIT 10`, `UPDATE t SET a = (SELECT b FROM u WHERE id = 1)`,
`UPDATE t SET a = 'where'`, `UPDATE t SET a = 1 -- WHERE id = 1`,
`DELETE t1 FROM t1 JOIN t2 ON t1.id = t2.id`, `WITH x AS (SELECT 1) DELETE FROM t`.

Not flagged: `UPDATE t SET a = 1 WHERE id = 1`, `DELETE FROM t WHERE id = 1`,
`UPDATE t1 JOIN t2 ON t1.id = t2.id SET t1.a = 1 WHERE t2.b = 2`,
`INSERT INTO t VALUES (1) ON DUPLICATE KEY UPDATE a = 1`,
`SELECT * FROM t FOR UPDATE`, `SELECT * FROM t`.

`decide_run`: normal + unbounded → `Confirm`; normal + bounded write → `Run`;
cautious + unbounded → one `Confirm` with `unbounded` filled; read-only +
unbounded → `Refuse`. An app-level test: running `DELETE FROM t` on a normal
connection opens the confirmation, and "Run anyway" sends it.

## Left to the builder

Exact dialog wording beyond the above, names of private helpers, how the
dialog lists both groups on a cautious connection.
