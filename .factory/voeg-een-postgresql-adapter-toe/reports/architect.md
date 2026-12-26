# Report: architect, PostgreSQL adapter

Factory: a08e169-dirty. Spec: `../spec.md` (rev. 1, `autonomous`).

The direction holds: a dialect value in core, a new adapter crate, unchanged port traits. The
spec is ready to split into five tickets.

## Decided

- `Dialect` is passed explicitly everywhere, without a default, so no call can quietly fall back
  to the MySQL rules.
- Each statement is prepared first (types, origins, exactly one command) and then run with the
  simple protocol (text for every type).
- The adapter reads the transaction status from the wire, because the driver throws it away.
- Row edits send text parameters and run in a transaction that must hit exactly one row.
- Units: U1 dialect seam, then U2 core rules, U3 adapter and U4 dialog/rows in parallel, then
  U5 wiring.

## Amended from the alignment

1. The connection's `database` is no schema: SQL tabs must not use it as their default (`app/actions.rs:72`).
2. `set_config(...)` in a `SELECT` switches the server's read-only mode off. The guard refuses it.
3. `COMMIT` of a failed transaction reports success while the server rolls back. The adapter
   returns an error instead.
4. DDL is transactional, so in manual commit it opens a transaction. This differs from MySQL.
5. The no-WHERE guard also looks inside CTEs and `EXPLAIN ANALYZE`.

## Rejected

| Alternative | Why |
|---|---|
| Sending a script in one go | One transaction for all; `VACUUM` and `CREATE DATABASE` fail; no types or origins |
| Binary results converted by us | Every type, extensions included, would need its own code |
| `SAVEPOINT` or `SELECT` probe for the status | An error in the server log for every idle check; a `SELECT` breaks a following `SET TRANSACTION` |
| `deadpool-postgres` | Reuse must see our transaction status to roll back what is open; plain `deadpool` with our own manager does that in a few lines (judged from its docs, not tried) |
| `public` in the search_path next to the chosen schema | A write could silently hit the wrong table |
| Reporting the primary index as `PRIMARY` | Shows a name that does not exist; `IndexInfo.primary` instead |

## Developers must not deviate from

- MySQL output and assertions unchanged; test shims only inside test code (spec 7).
- Prepare before running, and `status()` after an error before trusting the state.
- The guard table (4.3) and transaction table (4.4) are acceptance tests, row by row.
- U3's tests that need U2 are not weakened to pass earlier.

## Checked, and not checked

- Prototype on PostgreSQL 17: text and origins, text parameters, failed transactions, pooling,
  TLS (strict refuses a self-signed certificate, accept-invalid connects), COPY, killed
  connections, catalog queries.
- Not tried: servers other than 17, pgbouncer, the DDL builder, the replacements for
  `DISCARD ALL` and `DEALLOCATE ALL`, and the guard rules as code.
- Baseline before any change: `cargo test --workspace` passes. The database integration tests
  skip without their variables, so they checked nothing here. Clippy was not run.

## Remains

- Ticket for the orchestrator, separate from this task: an older build drops all saved
  connections when it meets an unknown driver, and overwrites the file on the next save (spec 9).
- No decision is waiting for a human.
- No production code changed, nothing committed or pushed.
