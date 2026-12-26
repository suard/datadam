# TICKET-5: Wire PostgreSQL into the app, with docs

status: done
assigned: dev-2
blocking: []
blocked-by: [2, 3, 4]
task: voeg-een-postgresql-adapter-toe
qa: full
branch: factory/voeg-een-postgresql-adapter-toe/u5

Spec: ../spec.md (sections named below are the contract)

Scope: `DriverConnector`, `main.rs`, `DriverKind::ALL`, welcome text, README, ARCHITECTURE.md (spec 6, 8, 9).

- [x] `DriverConnector` picks by `cfg.driver`; only `main.rs` names the adapters.
- [x] PostgreSQL can be chosen in the menu, the dialog and on the welcome screen.
- [x] Each guard call site has an app or worker test with a PostgreSQL connection that fails when the MySQL dialect is hard-coded there: `decide_run`, `sql_to_run`, `begins_before`, `RunOutcome`, `check_table_select` (reviewer-u1.md, "Request for U2").
- [x] The same for `ui/mod.rs` "SELECT in SQL editor" and the `result` name in `app/exporting.rs`.
- [x] The two missing tests from qa-u4.md: MySQL keeps its empty boolean (F1), and the dialog shows the database hint (F2).
- [x] README covers the driver, test commands, transactional DDL and the known limits; ARCHITECTURE.md lists the crate.
- [x] After a typed `RESET ALL` the rest of the script uses the chosen schema again, tested (reviewer-2-u3.md round 3, F1; `run.rs` in the adapter).
- [x] README limits name two more: reading a table waits as long as a tab holds an uncommitted lock on it, and rows whose key is a composite type or `regclass` cannot be opened or edited (qa-u3.md, F1 and F2).
- [x] README says how to connect behind PgBouncer (decisions.md, reviewer-2-u3 S1).
- [x] All integration tests pass on PostgreSQL 17, those waiting for U2 included. (Head f739d6a.)
- [x] MySQL and MariaDB integration tests pass on real servers. (MySQL 8.4.13 and MariaDB 11.8.10, 14/14 each, head f739d6a.)
- [x] Workspace tests and clippy are green. (Head f739d6a.)
