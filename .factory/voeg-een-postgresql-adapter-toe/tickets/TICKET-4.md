# TICKET-4: Connection dialog and row editor for PostgreSQL

status: done
assigned: dev-2
blocking: [5]
blocked-by: [1]
task: voeg-een-postgresql-adapter-toe
qa: full
branch: factory/voeg-een-postgresql-adapter-toe/u4

Spec: ../spec.md (sections named below are the contract)

Scope: spec 6 except `DriverConnector`. Owns `core/usecase/rows.rs` and `ui/{connection_dialog,row_editor,tabs}.rs`.

- [x] Switching the type replaces port and user only when they still hold the old type's default.
- [x] Row editor inputs follow the table in spec 6 on whole type names; an enum called `checkpoint` stays editable.
- [x] Time zone types stay text, so no offset is lost.
- [x] `RowEditor` takes its dialect in the constructor, without a MySQL start value; the checkbox uses `bool_text`.
- [x] The dialects of `RowEditor` and its `FieldSpec`s come from one value and cannot disagree.
- [x] Toolbar says "Schema:" for PostgreSQL; MySQL screens are unchanged.
- [x] UI tests use `FakeDatabase::with_flavor(Postgres)`. Workspace tests and clippy are green.
