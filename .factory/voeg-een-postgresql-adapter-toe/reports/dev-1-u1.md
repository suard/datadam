# Report: dev-1, U1 dialect seam

Factory: a08e169-dirty. Ticket: TICKET-1. Branch `factory/voeg-een-postgresql-adapter-toe/u1`,
head `dc623a6` (4 commits on `630a4d6`, not pushed).

Checks (on the committed head): tests 277/277 (baseline 252) · clippy `--workspace --all-targets` no lints · fmt ✓

The 277 include 11 MySQL integration tests that skip without a server. I also ran those against
a real MariaDB 10.11.10: 11/11. That was just before committing; afterwards only a test file of
the app changed. Cargo prints a future-incompatibility note about `block v0.1.6`; `main` does too.

## Done

- Spec 3.1, 3.2 and every call site of 3.3, plus the U1 row of section 8.
- `DriverKind::Postgres` with label, port and user; not in `ALL`; the MySQL connector refuses it.
- `sql.rs` and `FieldSpec::for_column` take the dialect and still read PostgreSQL as MySQL.
- New `tests/dialect_app.rs` drives the app with a PostgreSQL connection: SQL tab schema, sorting,
  peek filter, export table, row preview.
- PostgreSQL literals: 8 values with quotes, backslashes and both were run on PostgreSQL 17 with
  `standard_conforming_strings` on and off; all came back unchanged. This was a manual run; the
  unit test pins the same text.
- MySQL: no expected value or input was edited. The only existing test line that changed is the
  `ExportDialog::new` call in a test helper, which gained the dialect argument.

## Decisions

1. **`FieldSpec` has a public field `dialect`**, which 3.2 does not list. `bool_text(&self, on)`
   needs it. It returns `true`/`false` for PostgreSQL already.
2. **`RowEditor::new` starts with MySQL until `with_dialect` is called.** The spec asks for a
   builder like `with_caution`, so there is a start value. The app always calls the builder. This
   is a small exception to "no wrapper that assumes MySQL"; a constructor argument would remove it.
3. `ExportDialog::new` takes the dialect as an argument, because it builds its preview at once.
4. `FakeDatabase::with_flavor` also picks a matching version text (PostgreSQL: `17.2`).

## For the next units

- **U2:** the one place that ignores the dialect is `tokenize_with_state(_dialect, …)`.
  `tokenize_line` already reopens the new `LexState` cases with a prefix (`/*` repeated, `E'`,
  `$tag$`). `Standalone` is handled where effects are matched, but nothing returns it yet, so
  those arms are untested.
- **U3:** `key_filter` and `literal` do not remove NUL characters, which PostgreSQL text cannot
  hold. I did not test how the driver reacts to one.
- **U4:** `RowEditor::checkbox` and its `Bool` message still use the literals `1` and `0`; switch
  them to `bool_text`. `sql_tab` now has the dialect, for the "Schema:" label.

## For the architect

`'\xDEAD'::bytea` follows the spec, but it relies on `standard_conforming_strings = on`. It is
only used in exported SQL. `E'\\xDEAD'::bytea` would hold with either setting.

## Remains

Nothing for this ticket. My two test containers are removed.
