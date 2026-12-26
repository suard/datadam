# Report: dev-2, U4 connection dialog and row editor

Factory: a08e169-dirty. Ticket: TICKET-4. Branch `factory/voeg-een-postgresql-adapter-toe/u4`,
head `13922ee7c87a3789580254de7b25a11f1f967b95` (3 commits on `main` at `dc623a6`, without U2, not pushed).

Checks (on the committed head): tests 291/291 (round 1: 289, baseline 277) · clippy `--workspace --all-targets` no lints · fmt ✓

The 291 include 11 MySQL integration tests that skip without a server; I did not run those against
one. Cargo's note about `block v0.1.6` was there before.

## Round 2: delta on `58c7343`

One commit, only `ui/row_editor.rs`. Both fixes had a failing test first and apply to PostgreSQL only.

- **F1 fixed.** A value that arrives as `Cell::Binary` makes its field binary, whatever the type is
  called: read-only when editing, left out of a duplicate. Tested for both, with a domain (`blob3`)
  and with `text`, which stands for a value that is not UTF-8.
- **N1 fixed.** Unticking NULL on a boolean that had no value gives `false`, as the checkbox shows.
  A value from before comes back. When adding or duplicating a row, empty still means the default.
- **N3 fixed.** The comment is wrapped again. **N2** left as it is, as decided.

Not covered by F1: when the value is NULL, or for a new row, nothing shows that a domain is binary. The
field then takes text, and PostgreSQL reads what the user types as `bytea` input. No label is written.
Checked with unit tests only, not against a server.

## Done

- **Dialog:** another type brings its port and user, each only if it still holds the old type's
  default. The empty database field says "(same as user)" for PostgreSQL.
- **Row editor inputs:** PostgreSQL types are matched on their whole `format_type` name. `checkpoint`
  stays editable, types with a time zone stay text, and only `bytea` is read-only.
- **Checkbox:** reads and writes `bool_text`, so `true`/`false` for PostgreSQL, also for the default
  shown when adding a row.
- **Toolbar:** "Schema:" for PostgreSQL, "Database:" for MySQL and MariaDB.

## Decisions

1. **`RowEditor::new` takes the dialect and the table's columns**, and makes the `FieldSpec`s itself.
   So the two dialects come from one value. `with_dialect` is gone. A private `with_specs` remains;
   `new` and the unit tests in that file call it.
2. Choosing the type that is already chosen changes nothing.

## Files outside the ticket

- `app/data.rs`, `app/state.rs`, `app/mod.rs`: the call to the new constructor. `field_specs` became
  `columns`.
- `tests/row_input_app.rs`: its fixture now gives columns (`tinyint(1)`, `datetime`) instead of ready
  made specs. Its expected values are the same.
- `tests/dialect_app.rs`: two new tests. The setup of the existing row editor test moved to helpers.

MySQL: no expected value changed. The unit tests in `row_editor.rs` call `with_specs` with
`Dialect::MySql` instead of `new`.

## To watch

- I did not run the app by hand. PostgreSQL is not in `DriverKind::ALL` yet, so its button is not in
  the dialog. The tests send the message instead. QA can click it from U5 on.
- The input rules rest on the type names in the spec, not on a live server. U3 has to give
  `column_type` exactly as `format_type` writes it.
- Existing gap, not changed: duplicating a row also copies the value of a generated column, which I
  expect the server to refuse. From reading the code, not tested; it applies to MySQL too.

## Remains

Nothing for this ticket.
