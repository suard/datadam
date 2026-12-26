# QA: U4 connection dialog and row editor (round 1)

Verdict: **PASS_WITH_FINDINGS**. All seven acceptance boxes hold. The findings are two missing tests and one nit; none blocks landing.

- Factory: a08e169-dirty. Ticket: TICKET-4. Role: qa. Local mode.
- Pin `13922ee7c87a3789580254de7b25a11f1f967b95`, in my own clone. Baseline for MySQL: `dc623a6`.
- Servers: PostgreSQL 17 (`postgres:17-alpine`) and MariaDB 11.4.5, own containers.
- Human-eyes items pending: 0 new. The look-check of the dialog stays planned for M2.

## Acceptance boxes

| Box | Result | Evidence |
|---|---|---|
| Switching the type replaces port and user only when they hold the old default | Holds | 16,128 combinations of type, port, user and up to three switches, for new and saved connections, read back through Save: all as my own model says |
| Inputs follow the table in spec 6 on whole names; `checkpoint` stays editable | Holds | 87 columns made on the server; the input matches the column's type OID each time |
| Time zone types stay text | Holds | `timetz`, `timestamptz`, with and without precision: no picker, offset kept after saving |
| Dialect in the constructor; checkbox uses `bool_text` | Holds | Read in the code; `true`/`false` accepted by the server |
| Dialects of `RowEditor` and `FieldSpec` cannot disagree | Holds | `new` makes the specs itself; `with_specs` is private and otherwise only used by unit tests |
| "Schema:" for PostgreSQL; MySQL screens unchanged | Holds | Screenshots of the baseline and the pin, see below |
| UI tests use `with_flavor(Postgres)`; tests and clippy green | Holds | Below |

## Checks

| Check | Result |
|---|---|
| `cargo test --workspace` | 291 passed, 0 failed, 0 ignored |
| `cargo test -p datadam-mysql` against MariaDB 11.4.5 | 14/14, of which 11 integration, none skipped |
| `cargo clippy --workspace --all-targets -- -D warnings` | clean; only the known `block v0.1.6` note |
| `cargo fmt --all --check` | clean |

## Findings

### F1. minor: no test that MySQL keeps its empty boolean

`crates/datadam/src/ui/row_editor.rs`, `RowEditorMessage::Null`. Decided: unticking NULL on a boolean writes `false` for PostgreSQL only.
Taking out `self.dialect == Dialect::Postgres` leaves all tests green, so a change to MySQL there would go unnoticed.
The code is right: MySQL still writes `''`. Suggestion: the same test with `tinyint(1)` and `Dialect::MySql`.

### F2. minor: no test that the dialog shows the database hint

`crates/datadam/src/ui/connection_dialog.rs`, the `Database` field. The test calls `database_hint()`, not the screen. Writing a fixed
`"(optional)"` in the field leaves all tests green. The code is right: "(same as user)" is on my screenshot.

### F3. nit: a computed boolean default shows as unticked

`row_editor.rs`, `checkbox`. A column with `DEFAULT (NOT false)` shows an unticked box in a new row, with the note
`(default: (NOT false))` next to it. Saving uses the default, so the row gets `true`. Only the constants `true` and `false` are recognised.

## Behaviour to know, not a finding

- Unticking NULL on a number, date, `uuid`, `jsonb` or a domain over `boolean` while editing sends an empty text. PostgreSQL refuses
  it with a clear error and nothing changes. The decision covers only `boolean`.
- As dev-2 reports: a domain over `bytea` without a value takes text. The preview for `\x01` is `E'\\x01'`, which is valid `bytea` input.

## Test plan and what was run

1. **Types and values.** For each of 87 columns I took the type name from `format_type` and let the app's own `RowEditor` make the edit: change a value,
   fill a NULL, set NULL, duplicate, duplicate with a change, add, add NULL. I ran both the previewed SQL and the statement with
   parameters, as text, and compared the stored value with the server's own reading of what was typed. 1,364 checks, 0 wrong. Included:
   - enums called `checkpoint`, `boolean`, `text`, `Date`, `blob_kind`, `tinyint` and `timestamp without time zone`, and `date`, `text`
     and `bytea` in another schema;
   - domains, arrays, ranges, geometric types, a composite type, `citext`, `hstore`;
   - quotes, backslashes, newlines, emoji and an injection attempt, in a schema and column with a quote in their name.
2. **Binary.** `bytea` and a domain over it: never written when editing, left out of a duplicate.
3. **Pickers.** Fractions of a second survive. `infinity`, a BC date, the year 12026 and `24:00:00` stay as they are when the picker opens.
4. **Checkbox.** 15 cases of default, NULL and "Use default", for PostgreSQL and MySQL.
5. **Screens.** Dialog, SQL tab and row editor for the three types, on the baseline and the pin. For MySQL and MariaDB the only differences are the progress line,
   the status dot, the toast timer and the like, which also differ between two runs of the same build. I looked at the PostgreSQL dialog and row editor myself.
6. **Do the tests notice?** 16 mutations: 14 caught, the other two are F1 and F2.

Not tested: clicking PostgreSQL in the dialog and saving through an adapter; both come in U5. The adapter must give `column_type`
exactly as `format_type` writes it.

My containers and clones are removed.
