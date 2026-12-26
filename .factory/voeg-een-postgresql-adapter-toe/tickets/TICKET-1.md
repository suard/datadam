# TICKET-1: Dialect seam in core and at every call site

status: done
assigned: dev-1
blocking: [2, 3, 4, 5]
blocked-by: []
task: voeg-een-postgresql-adapter-toe
qa: suite
branch: factory/voeg-een-postgresql-adapter-toe/u1

Spec: ../spec.md (sections named below are the contract)

Scope: spec 3 in full and the U1 row of spec 8.

- [x] `Dialect` has no `Default`; every function of spec 3.1 works for both dialects, with unit tests.
- [x] Postgres literals and `key_filter` are tested with quotes, backslashes and both together (injection boundary).
- [x] Every signature and type in 3.2 and every call site in 3.3 is done.
- [x] `DriverKind::Postgres` exists but is not in `ALL`; the MySQL connector refuses it.
- [x] MySQL output is byte-identical; no existing expected value or input is edited. Shims with the old names exist only in test code (spec 7).
- [x] Workspace tests and clippy are green.
