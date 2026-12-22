# Table Info Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** An "Info" view in the Structure tab with a table's properties from `information_schema.TABLES`, an on-demand exact row count, and the estimate in the data tab's result bar.

**Architecture:** Driver trait gets `table_properties` and `count_rows`; the worker gets two requests; `StructureTab` gets `props: Load<TableProps>` and `count: CountState`; `StructureView::Info` renders a key/value list. Pure formatting helpers (`human_size`, `thousands`) live in `src/ui/format.rs` with unit tests.

**Tech Stack:** Rust, iced 0.14, mysql_async 0.37.

**Spec:** docs/superpowers/specs/2026-12-22-table-info-design.md

## Global Constraints

- Only reads: `SELECT … FROM information_schema.TABLES` and `SELECT COUNT(*)`; allowed in every connection mode (read-only included).
- Missing values (NULL, views) show `—`.
- Sizes in binary units: `B`, `KiB`, `MiB`, `GiB`, `TiB`, one decimal above bytes (`12.4 MiB`); numbers with `,` thousands separators.
- Rows line: `≈ 1,204 (estimate)`; after counting `1,231 (counted at 14:03)`; button label `Count exactly`; spinner while counting; the estimate stays until the count is done.
- Data tab result bar: `20 row(s) · ≈ 1,204 in table` when the navigator's `TableInfo.rows_estimate` for that table is known; data tabs only.
- Properties load with the structure when the Structure tab opens; a failure shows only in the Info view.

## Review Focus

- A view (`TABLE_TYPE = VIEW`): sizes, engine, auto increment are NULL → `—`, no crash; Count exactly still works.
- Table name needing quoting (backtick, space, reserved word) in `COUNT(*)` → quoted with `quote_ident`, counts correctly.
- Count response arriving after the tab closed or for another tab → ignored.
- Huge values (`DATA_LENGTH` > 4 GiB, row counts > u32) → u64 all the way, formatted right.
- `UPDATE_TIME`/`CREATE_TIME` NULL or a date type mysql_async returns as `Value::Date` → formatted `YYYY-MM-DD HH:MM:SS` or `—`.

---

### Task 1: Driver — table properties and exact count

**Files:** `src/db/mod.rs`, `src/db/mysql.rs`, `tests/mysql_integration.rs`

**Produces:**
```rust
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TableProps {
    pub kind: TableKind, pub engine: Option<String>, pub row_format: Option<String>,
    pub rows_estimate: Option<u64>, pub avg_row_length: Option<u64>,
    pub data_length: Option<u64>, pub index_length: Option<u64>,
    pub auto_increment: Option<u64>, pub collation: Option<String>,
    pub created: Option<String>, pub updated: Option<String>, pub comment: String,
}
async fn table_properties(&self, database: &str, table: &str) -> Result<TableProps>;
async fn count_rows(&self, database: &str, table: &str) -> Result<u64>;
```
- [ ] Integration test `table_properties_and_count`: create `datadam_info.t` (InnoDB, `AUTO_INCREMENT` column, comment `'hello'`), insert 3 rows, and a view `v`; assert `kind == Table`, `engine == Some("InnoDB")`, `comment == "hello"`, `auto_increment == Some(4)`, `created.is_some()`, `count_rows == 3`; for `v`: `kind == View`, `data_length == None`, `count_rows == 3`.
- [ ] Run against MariaDB (port 3307): fails to compile → implement (dates via `Value::Date` → `YYYY-MM-DD HH:MM:SS`, `COUNT(*)` with `table_ref`) → passes.

### Task 2: Worker, state and loading

**Files:** `src/worker.rs`, `src/app.rs`

**Produces:**
```rust
Request::TableProps { conn, tab, database, table } → Response::TableProps(TabId, Result<TableProps, String>)
Request::CountRows  { conn, tab, database, table } → Response::RowCount(TabId, Result<u64, String>)
pub enum CountState { Idle, Counting, Done { rows: u64, at: String /* HH:MM */ }, Failed(String) }
StructureTab { …, pub props: Load<TableProps>, pub count: CountState }
Message::CountRows(TabId)
```
- Both `LoadStructure` dispatch sites also dispatch `TableProps`.
- Responses for a closed tab or a non-structure tab are ignored.
- [ ] Test (in `tests/fk_app.rs` style, new file `tests/table_info_app.rs`): open a structure tab via `Action::OpenStructure`, feed `Response::TableProps` and `Response::RowCount`; assert state; feed `RowCount` for an unknown tab id → no panic, no change.

### Task 3: Info view and result-bar estimate

**Files:** `src/ui/format.rs` (new), `src/ui/tabs.rs`, `src/ui/mod.rs`

**Produces:** `pub fn human_size(bytes: u64) -> String`, `pub fn thousands(n: u64) -> String`.
- [ ] Unit tests: `human_size(0) == "0 B"`, `human_size(1023) == "1023 B"`, `human_size(1536) == "1.5 KiB"`, `human_size(13_002_342) == "12.4 MiB"`, `human_size(5 * 1024u64.pow(3)) == "5.0 GiB"`; `thousands(0) == "0"`, `thousands(1204) == "1,204"`, `thousands(1_234_567) == "1,234,567"`.
- [ ] `StructureView::Info` button "Info" after "DDL"; key/value list (names weak, values selectable-looking, `—` for None); Rows line with `Count exactly` (`style::secondary`) / spinner / counted text.
- [ ] Data tab result bar: append `· ≈ {thousands} in table` from `ConnState.tables[database]` Ready list.
- [ ] Snapshot check (temporary iced_test test): Info view for a table and for a view, light + dark; data tab bar. Look at them.

### Task 4: Docs and verification

- [ ] README feature line under Structure.
- [ ] Full `cargo test` (with MariaDB on 3307), clippy clean; final review; report; ask before commit.
