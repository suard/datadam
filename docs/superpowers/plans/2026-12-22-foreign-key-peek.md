# Foreign Key Peek Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Click a foreign key value in a result to see the referenced row in a small floating window, follow further keys with a back stack.

**Architecture:** The driver reports each result column's origin (db, table, column) and lists a database's foreign keys; the app caches them per connection+database and maps result columns to foreign keys. A `FkPeek` state (stack of entries, each loading/ready/missing) is shown as a floating window at the mouse, like the context menu.

**Tech Stack:** Rust, iced 0.14, mysql_async 0.37.

**Spec:** docs/superpowers/specs/2026-12-22-foreign-key-peek-design.md

## Global Constraints

- Only reads (works on read-only connections); one window at a time.
- `↗` only on non-NULL values of a column that is part of a foreign key whose columns are all in the result.
- Plain click selects, double-click edits — unchanged. Open via `↗` click, Cmd/Ctrl+click, or the cell menu entry "Show referenced row (<table>)".
- Window: title `<db>.<table> · <key label>`, spinner while loading, vertical column → value list, NULL greyed, binary `[BLOB n bytes]`, `←` back, "Open table", `✖`; Esc / click outside closes; missing row: "No row in <table> with <key label>".
- FKs loaded per (connection, database) once, query from the spec; `RefreshDatabases` clears that connection's cache.
- No commit/push until the user asks.

## Review Focus

- Result column with an alias or expression (`SELECT o.customer_id AS c`, `SELECT 1+customer_id`) → alias on a real column keeps its origin, expression gets none (no `↗`).
- Composite FK with one column missing from the result → no `↗` on the other (Task 2 test).
- FK cache still loading when the result arrives → `↗` appears once loaded, no crash (cells simply have no `↗` until then).
- Back stack: follow 3 keys, go back twice → second entry shown, its data intact (Task 3 test).
- Window opened, then tab closed or result re-run → window closes or stays valid (it holds its own data; closing the tab closes it).

---

### Task 1: Driver — column origin, foreign keys, referenced row

**Files:** `src/db/mod.rs`, `src/db/mysql.rs`, `src/worker.rs`, `tests/mysql_integration.rs`

**Produces:**
```rust
// db/mod.rs
pub struct ColumnMeta { pub name, pub type_name, pub origin: Option<ColumnOrigin> }
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ColumnOrigin { pub database: String, pub table: String, pub column: String }
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForeignKey { pub name: String, pub table: String, pub columns: Vec<String>,
    pub ref_database: String, pub ref_table: String, pub ref_columns: Vec<String> }
// Connection trait
async fn foreign_keys(&self, database: &str) -> Result<Vec<ForeignKey>>;
/// `None` when no row matches. Values cut like the grid.
async fn fetch_referenced(&self, database: &str, table: &str, key: &RowKey)
    -> Result<Option<(Vec<ColumnMeta>, Vec<Cell>)>>;
// worker.rs
Request::ForeignKeys { conn, database }  -> Response::ForeignKeys(ConnId, String, Result<Vec<ForeignKey>, String>)
Request::FetchReferenced { conn, peek: u64, database, table, key }
    -> Response::Referenced(u64, Result<Option<(Vec<ColumnMeta>, Vec<Cell>)>, String>)
```
- Origin from `Column::schema_str()`, `org_table_str()`, `org_name_str()`; `None` when org_table or org_name is empty.

- [ ] **Step 1: Integration test** `foreign_keys_and_referenced_row` (skips without `DATADAM_TEST_PORT`): create `datadam_fk` with `country(code CHAR(2) PK)`, `customer(id PK, country CHAR(2) FK→country.code)`, `orders(id PK, customer_id FK→customer.id)`, and a composite `a(x,y PK)` / `b(id, ax, ay, FK (ax,ay)→a(x,y))`. Assert: `foreign_keys("datadam_fk")` has 3 keys, the composite one with `columns == ["ax","ay"]`, `ref_columns == ["x","y"]`; `execute("SELECT o.customer_id AS c, 1+o.id FROM orders o")` → column 0 origin `("datadam_fk","orders","customer_id")`, column 1 origin `None`; `fetch_referenced(.., "customer", id=1)` → `Some` with columns incl. `country`; id=999 → `None`.
- [ ] **Step 2:** run with MariaDB → fails to compile; **Step 3:** implement; update the 6 other `ColumnMeta {}` literals with `origin: None`; **Step 4:** test passes, `cargo test` green.

### Task 2: Foreign key cache and cell mapping

**Files:** `src/app.rs` (new `src/fk.rs` for pure logic)

**Produces:**
```rust
// fk.rs
/// For each result column: the foreign key it belongs to, if all of that key's columns are in the result.
pub fn link_columns(columns: &[ColumnMeta], keys: &[ForeignKey]) -> Vec<Option<ColumnLink>>;
#[derive(Clone, Debug, PartialEq)]
pub struct ColumnLink { pub fk: ForeignKey, pub database: String, /// result column per key column
    pub positions: Vec<usize> }
impl ColumnLink { pub fn key(&self, row: &[Cell]) -> Option<RowKey> /* None if any NULL/binary */; }
// app.rs
ConnState gains fks: HashMap<String, Load<Vec<ForeignKey>>>
App::links(&self, tab) -> Vec<Option<ColumnLink>>  // empty Vec when nothing known; requests missing databases (via a queue drained in update)
```
- [ ] **Step 1: Tests** in `fk.rs`: `links_single_column_key`, `composite_key_needs_all_columns` (missing `ay` → both `None`), `alias_keeps_origin_link` (column named `c`, origin customer_id → linked), `null_value_has_no_key`.
- [ ] **Step 2:** fail; **Step 3:** implement; request FKs for every database in the shown result's origins when a `QueryDone` arrives (and for a data tab's database on open); `RefreshDatabases` clears `fks`; **Step 4:** pass.

### Task 3: Peek window

**Files:** `src/ui/fk_peek.rs` (new), `src/app.rs`, `src/ui/results.rs`, `src/ui/mod.rs`

**Produces:**
```rust
pub struct FkPeek { pub conn: ConnId, pub at: Point, pub stack: Vec<PeekEntry>, next_id: u64 }
pub struct PeekEntry { pub id: u64, pub database: String, pub table: String, pub key: RowKey,
    pub state: PeekState }
pub enum PeekState { Loading, Missing, Failed(String), Ready { columns: Vec<ColumnMeta>, cells: Vec<Cell> } }
impl FkPeek {
    pub fn open(conn, at, database, table, key) -> (Self, u64 /*request id*/);
    pub fn follow(&mut self, database, table, key) -> u64;  // pushes
    pub fn back(&mut self);                                  // pops, never below 1
    pub fn loaded(&mut self, id: u64, result: Result<Option<(Vec<ColumnMeta>, Vec<Cell>)>, String>);
    pub fn current(&self) -> &PeekEntry;
}
Message::PeekCell { tab, row, col }  // from ↗, Cmd+click, menu
Message::PeekFollow(usize /*column in current entry*/), Message::PeekBack, Message::PeekClose, Message::PeekOpenTable
```
- Results grid: `result_grid` takes `links: &[Option<ColumnLink>]`; linked non-NULL cells render value + `↗` button (`Message::PeekCell`); CellPress with `modifiers.command()` sends PeekCell instead of selecting. Cell menu entry "Show referenced row (<ref_table>)".
- Window: floating at `at` like `popup_menu` (clamped to the window), width 420, max height 480 scrollable; inside the window links come from `links` over the entry's own columns (needs the ref database's FKs; request them on load).
- Open table: `Action::OpenData` on ref table, then set its filter to the key condition (`` `col` = 'v' AND … `` via `quote_ident`/`literal`) and reload; closes the window.
- Esc closes; a click outside (any `CellPress`, menu, tab switch) closes it.

- [ ] **Step 1: Tests** in `fk_peek.rs`: `follow_and_back_keep_entries` (open, follow ×2, back ×2 → first entry Ready with its data), `late_response_for_popped_entry_is_ignored`, `missing_row_state`.
- [ ] **Step 2:** fail; **Step 3:** implement; **Step 4:** `cargo test`, clippy clean.

### Task 4: Docs and verification

- [ ] README feature line.
- [ ] Temporary iced_test snapshot (backup/restore Cargo files): data tab with `↗` cells and an open peek window after one follow (feed Responses directly). Look at it.
- [ ] Integration test against MariaDB, full `cargo test`, clippy; report; ask before commit.
