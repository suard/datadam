# TICKET-3: datadam-postgres adapter

status: done
assigned: dev-1
blocking: [5]
blocked-by: [1]
task: voeg-een-postgresql-adapter-toe
qa: full
branch: factory/voeg-een-postgresql-adapter-toe/u3

Spec: ../spec.md (sections named below are the contract)

Scope: spec 5 and the integration tests of spec 7. Owns `crates/datadam-postgres`, root `Cargo.toml` and `Cargo.lock`.

- [x] Every `Database` and `Session` method follows 5.3 and 5.4; only `PgConnector` is public. _(`PgConnector` is the only `pub` item of lib.rs, and its modules are private)_
- [x] A row edit commits only when exactly one row was hit; the inheritance case is tested. _(`an_edit_that_hits_two_rows_changes_none`)_
- [x] `COMMIT` in a failed transaction is an error, never a success. _(session commit: `a_failed_transaction_can_only_be_rolled_back`; typed `END`: `end_of_a_failed_transaction_is_no_success`, which needs U2)_
- [x] Read-only connections are refused writes by the server too. _(`read_only_connections_are_refused_writes_by_the_server`)_
- [x] A read-only connection stays read-only after a statement switched the default off (`set_config`, `query_to_xml`, a user function), in the pool and in a session (amendment to spec 5 in decisions.md). _(`read_only_survives_a_statement_that_switches_it_off`)_
- [x] Integration tests pass on PostgreSQL 17, TLS cases included, and skip without `DATADAM_TEST_PG_PORT`. _(29/29 on 13cf5a4, three runs)_
- [x] Tests that need U2 are listed in the report, not weakened; they pass once U2 has landed. _(four, see the report; they pass since U2 was merged in, 13cf5a4)_
- [x] `binary_literal` for PostgreSQL gives `E'\\xDEAD'::bytea` (amends spec 3.1). _(31ae82e; equal on PostgreSQL 17 with `standard_conforming_strings` on and off)_
- [x] A NUL character in an edited value or a key gives a readable error, tested. _(`a_nul_character_gives_a_readable_error`)_
- [x] No port trait changed. Workspace tests and clippy are green. _(354/354 on 13cf5a4; `ports.rs` equals `main`)_
