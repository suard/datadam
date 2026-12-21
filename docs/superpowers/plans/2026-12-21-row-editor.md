# Row Editor Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Edit, add, duplicate and delete rows of a table from the data viewer through a form dialog.

**Architecture:** Driver-neutral edit types in `db::edit`; the MySQL driver builds parameterized SQL and runs it. The worker gets fetch/apply requests. The app keeps an optional `RowEditor` (dialog state, `ui::row_editor`) and an optional delete confirmation; data tabs also load the table structure to know the primary key.

**Tech Stack:** Rust, iced 0.14, mysql_async 0.37.

**Spec:** `docs/superpowers/specs/2026-12-21-row-editor-design.md`

## Global Constraints

- Values always go as parameters; identifiers via `quote_ident`.
- UPDATE and DELETE always end in `LIMIT 1` and match all primary key columns.
- Never write a value that was not fully loaded: edit/duplicate fetch the row again, untruncated.
- Binary columns are never written.
- Only the data viewer edits; SQL results stay read-only.

## Review Focus

- Composite primary keys: WHERE must use every key column, in key order.
- A key value of NULL cannot happen for a PRIMARY key, but a key column missing from the result (e.g. hidden by a view) must make the table read-only.
- Text with quotes, backslashes and newlines round-trips unchanged.
- UPDATE with unchanged values (0 affected rows) is success, not "row not found".
- Insert with every field empty must still work (`INSERT INTO t () VALUES ()`).

---

### Task 1: Edit types and SQL builders

**Files:** Create `src/db/edit.rs`; modify `src/db/mod.rs` (module, trait), `src/db/mysql.rs`.

**Interfaces:**
- Produces:
  - `pub enum EditValue { Null, Text(String) }`
  - `pub struct RowKey(pub Vec<(String, String)>)` — key column → value text.
  - `pub enum RowEdit { Update { database, table, key: RowKey, set: Vec<(String, EditValue)> }, Insert { database, table, values: Vec<(String, EditValue)> }, Delete { database, table, key: RowKey } }`
  - `RowEdit::describe(&self) -> String` (e.g. "Updated shop.customer id = 42").
  - `mysql::edit_sql(&RowEdit) -> (String, Vec<EditValue>)` and `mysql::preview_sql(&RowEdit) -> String` (values inlined as escaped literals, for display only).
  - `Connection::fetch_row(&self, database: &str, table: &str, key: &RowKey) -> Result<Vec<Cell>>` (error when 0 or >1 rows; no truncation).
  - `Connection::apply_edit(&self, edit: &RowEdit) -> Result<u64>` (affected rows; 0-row UPDATE re-checks key existence on the same connection; 0-row DELETE/not-found is an error).

- [ ] Unit tests in `mysql.rs`: `edit_sql_update_uses_all_key_columns` (composite key → ``UPDATE `d`.`t` SET `a` = ? WHERE `k1` = ? AND `k2` = ? LIMIT 1``, params in that order), `edit_sql_insert_empty_uses_empty_values` (``INSERT INTO `d`.`t` () VALUES ()``), `preview_escapes_quotes` (`O'Brien\` → `'O\'Brien\\'`).
- [ ] Implement; `convert_value` gets a `truncate: bool` flag.
- [ ] Integration test in `tests/mysql_integration.rs`: insert, fetch, update (incl. same value → Ok), update text with quotes/newline round-trips, delete, delete again → error.
- [ ] `cargo test`, commit.

### Task 2: Worker requests

**Files:** `src/worker.rs`.

- Produces: `Request::FetchRow { conn, tab, key: RowKey }` with database/table, → `Response::RowFetched(TabId, Result<Vec<Cell>, String>)`; `Request::ApplyEdit { conn, tab, edit: RowEdit }` → `Response::EditDone { tab, edit: RowEdit, result: Result<u64, String> }`.

### Task 3: Key detection in data tabs

**Files:** `src/app.rs`.

- `DataTab.structure: Load<TableStructure>`, loaded with `Request::LoadStructure` when the tab opens; `Response::Structure` also fills data tabs.
- `DataTab::edit_columns(&self) -> Result<Vec<usize>, String>`: indexes (in the shown result) of the PRIMARY key columns, or the reason it is read-only ("Loading table structure…", "Views can't be edited", "No primary key", "Key column `x` is binary", "Key column `x` not in result").
- `DataTab::row_key(&self, row: usize) -> Option<RowKey>`.

### Task 4: Row editor dialog

**Files:** Create `src/ui/row_editor.rs`; modify `src/ui/mod.rs`, `src/app.rs`.

- `RowEditor { tab, mode: Edit(RowKey) | Insert, columns: Vec<FieldSpec>, values: Vec<Field>, original, status }`; fields: text input or `text_editor` (TEXT/JSON/BLOB-ish text types or value with newline), NULL checkbox for nullable, binary read-only.
- `RowEditor::edit(&self) -> Option<RowEdit>`: Update with changed fields only (None when nothing changed); Insert leaves out empty non-NULL fields.
- Messages `RowEditorMessage`; app message `RowEditor(RowEditorMessage)`; opens in Loading state until `RowFetched`.
- Delete confirmation: `App.confirm_delete: Option<(TabId, RowKey)>` small modal.
- Unit tests: `update_contains_only_changed_fields`, `insert_skips_empty_fields`, `null_checkbox_wins_over_text`.

### Task 5: Entry points and polish

**Files:** `src/ui/results.rs`, `src/ui/tabs.rs`, `src/ui/mod.rs`, `README.md`.

- Grid takes `editable: bool`; cells get `on_double_click(Message::Do(Action::EditRow(tab, row)))`.
- Cell menu adds Edit row…, Duplicate row…, Delete row (data tabs, editable only).
- Toolbar: `+ Add row`; read-only reason as weak text when not editable.
- After `EditDone` Ok: close dialog, reload tab, toast + log. Err: dialog shows error (shake).
- README feature line; roadmap item "Editing cells" updated.
- Snapshot check of the dialog, `cargo clippy --all-targets`, `cargo test`, commit.
