# Connection modes: read only, normal, cautious

## Intent

A guard rail against accidents, e.g. on production. Not a security boundary:
only database grants (a user with SELECT rights only) make read-only
watertight. The README says so.

## Decisions (agreed)

- Per connection `mode`: **Read only**, **Normal** (default), **Cautious**.
  Chosen in the connection dialog; changing it on an open connection
  reconnects (as any saved change does).
- Visible: a badge next to the connection in the navigator, in its tabs and
  in the SQL toolbar: 🔒 read only (grey), ⚠ cautious (orange).
- **Read only**
  - Row editing is off (double-click, menu, "+ Add row"), reason shown.
  - The SQL editor classifies statements and refuses the whole run before
    anything is sent, naming the offending statement.
  - Every pooled session runs `SET SESSION TRANSACTION READ ONLY` (as a
    `mysql_async` setup command, so it is re-applied after a connection reset):
    the server itself refuses DML the classifier might miss.
- **Cautious**
  - A SQL run with writing statements first shows a confirmation ("You are
    about to change data on Prod", the first statements, Run anyway / Cancel);
    one confirmation per run.
  - Row editor Save/Add asks for confirmation with the SQL; the delete
    confirmation turns orange and names the connection.

## Classifier (`sql::is_write`)

Fail safe: a statement counts as reading only if it starts with SELECT, SHOW,
DESCRIBE/DESC, EXPLAIN, USE, HELP, WITH, TABLE, VALUES or `(`, and contains
none of INSERT, UPDATE (except `FOR UPDATE`), DELETE, REPLACE, OUTFILE,
DUMPFILE (covers `SELECT … INTO OUTFILE`, `EXPLAIN ANALYZE DELETE`, CTEs that
write). Everything else, including SET (which could turn the read-only session
off), CALL, DO and unknown statements, counts as writing. Comments and string
contents are ignored (tokenizer).

## Found while designing

The data viewer pastes WHERE / ORDER BY into its SELECT and the server runs
multiple statements, so `1; DROP TABLE x` in the filter would run a DROP —
which a READ ONLY session does not stop. The data viewer now refuses a filter
or order that makes more than one statement, in every mode.

## Non-goals

- Managing database grants.
- Per-statement confirmation inside one script run.
