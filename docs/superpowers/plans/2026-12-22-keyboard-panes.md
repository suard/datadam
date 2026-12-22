# Keyboard Navigation Between Panes Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Tab/Shift+Tab move between the Navigator, the SQL editor and the result grid; arrows move through the grid (Shift extends) and the navigator tree; Tab indents inside the SQL editor.

**Architecture:** `App` keeps the active pane. The existing `shortcut` subscription turns Tab/arrows/Enter that no widget used into one `Message::NavKey`; `App::update` routes it to the active pane, changing the existing `GridSelection` or `app.selected`, and returns scroll/focus tasks. A small click widget makes a click anywhere in a pane activate it.

**Tech Stack:** Rust, iced 0.14 (`pane_grid`, `text_editor`, `scrollable`, widget operations), iced_test (dev).

**Spec:** `docs/superpowers/specs/2026-12-22-keyboard-panes-design.md`

## Global Constraints

- Keys go to the app only when the event status is `Ignored` (a widget did not use them); dialogs/menus/peek keep capturing via `focus::trap`.
- Tab order: Navigator → SQL editor (SQL tab only) → grid (only when the active tab shows a result with rows) → Navigator. The Log pane is never in it.
- First arrow in a grid without a selection selects (0, 0); arrows stop at the edges.
- Editor indentation: 4 spaces.
- Active pane border: 1.5 px, theme primary colour.
- A pane that no longer exists for the active tab counts as Navigator.
- Moving pane with Tab/Shift+Tab unfocuses any focused text field/editor (and focuses the editor when the target is the editor).
- Esc clears the grid selection only when the grid is the active pane.
- Cmd+A / Cmd+C behave as today.

## Review Focus

1. Tab while a data-tab filter field has text focus: pane moves and the field loses focus (arrows then reach the grid).
2. Arrow in a grid whose result changed (new run, sort) after a selection: selection was reset by `changed()`; the first arrow selects (0,0), never indexes out of range.
3. A grid with zero rows or a result without rows (affected-rows only) is skipped in the Tab order, and arrows with that pane stale do nothing.
4. Navigator ↓ past a connection that is expanded but still connecting / failed / loading: only real nodes (`Node`) are visited; busy/error/note rows are skipped.
5. Shift+Tab while the SQL editor has focus: editor loses focus, pane moves back to Navigator; text is not changed.

---

### Task 1: Active pane, NavKey message, Tab cycling, border

**Files:**
- Modify: `src/app.rs` (state, `Message`, `shortcut`, `update`, Esc rule)
- Modify: `src/ui/mod.rs` (navigator pane border), `src/ui/tabs.rs` (editor/grid border), `src/ui/style.rs` (`pane_active`)
- Test: `tests/keyboard_app.rs` (new)

**Interfaces:**
- Produces:
  - `pub enum ActivePane { Navigator, Editor, Grid }` (Clone, Copy, Debug, PartialEq, Eq) in `src/app.rs`, re-exported from `datadam::app`.
  - `App::pane: ActivePane` (private field, start `Navigator`) and `pub fn active_pane(&self) -> ActivePane` — returns `Navigator` when the stored pane is not in `pane_order()`.
  - `pub fn pane_order(&self) -> Vec<ActivePane>`.
  - `Message::NavKey { key: keyboard::key::Named, shift: bool }` — produced by `shortcut` for Tab, ArrowUp/Down/Left/Right, Enter when status is `Ignored` and no Cmd/Ctrl/Alt modifier.
  - `Message::PaneClicked(ActivePane)` — sets the pane (used by Task 2).
  - `pub fn editor_id(tab: TabId) -> iced::widget::Id` in `src/ui/tabs.rs`, set on the SQL `text_editor`.
  - `style::pane_active(theme) -> container::Style`.

- [ ] **Step 1: Write failing tests** in `tests/keyboard_app.rs` (helper `app()` like `tests/table_info_app.rs`; helpers to open a SQL tab with a result of 3 rows × 2 columns via `Action::OpenSql` + `Response::QueryDone`):
  - `tab_cycles_navigator_editor_grid_in_a_sql_tab`: start `Navigator`; NavKey Tab → `Editor`; Tab → `Grid`; Tab → `Navigator`.
  - `shift_tab_goes_back`: from `Navigator`, Tab with shift → `Grid`.
  - `without_tabs_only_the_navigator`: no tabs, Tab → stays `Navigator`.
  - `grid_without_rows_is_skipped`: SQL tab whose result has no rows → order `[Navigator, Editor]`.
  - `closing_the_tab_falls_back_to_the_navigator`: pane `Grid`, close tab → `active_pane() == Navigator`.
  - `esc_keeps_the_selection_unless_the_grid_is_active`: selection set via `CellPress`, `PaneClicked(Editor)`, `Message::Escape` → selection still `Some`; `PaneClicked(Grid)`, Escape → `None`.
- [ ] **Step 2: Run** `cargo test --test keyboard_app` — Expected: FAIL (does not compile: `ActivePane`, `NavKey` missing).
- [ ] **Step 3: Implement** the interfaces above. NavKey Tab with a pane change returns a task that unfocuses every focusable (`iced::advanced::widget::operate(focusable::unfocus())` or equivalent in iced 0.14) and, for `Editor`, then `operation::focus(editor_id(tab))`. Arrow/Enter NavKeys are no-ops in this task. Border: navigator pane container uses `style::pane_active` when `active_pane() == Navigator`; in a SQL tab the editor split-pane and the grid split-pane get it when active; in a data tab the area around the grid.
- [ ] **Step 4: Run** `cargo test --test keyboard_app` — Expected: PASS. Then `cargo test` and `cargo clippy --all-targets` — Expected: green, no new warnings.
- [ ] **Step 5: Commit** `Add an active pane and move between panes with Tab`.

### Task 2: Click anywhere in a pane activates it

**Files:**
- Create: `src/ui/pane_click.rs` (`pub mod pane_click;` in `src/ui/mod.rs`)
- Modify: `src/ui/mod.rs`, `src/ui/tabs.rs` (wrap panes)
- Test: in `src/ui/pane_click.rs` (iced_test simulator)

**Interfaces:**
- Consumes: `Message::PaneClicked(ActivePane)` from Task 1.
- Produces: `pub fn pane_click<'a, Message: Clone + 'a>(content: impl Into<Element<'a, Message>>, on_press: Message) -> Element<'a, Message>` — publishes `on_press` on a left mouse press / finger press inside its bounds, **even when a child captured the event**; never captures itself.

- [ ] **Step 1: Write failing tests** in `src/ui/pane_click.rs`: `a_press_on_a_button_inside_still_reports_the_pane` (simulator: `pane_click(button("x").on_press(A), B)`, click "x" → messages contain both A and B); `a_press_outside_reports_nothing`.
- [ ] **Step 2: Run** `cargo test --lib pane_click` — Expected: FAIL (missing).
- [ ] **Step 3: Implement** the widget (pattern: `Keys` in `src/ui/focus.rs` — forward everything to the child, then check the press). Wrap: navigator pane body → `Navigator`; SQL tab toolbar + editor split pane → `Editor`; SQL result split pane → `Grid`; data tab body (filter fields + grid) → `Grid`.
- [ ] **Step 4: Run** `cargo test` — Expected: PASS; clippy clean.
- [ ] **Step 5: Commit** `Make a click anywhere in a pane activate it`.

### Task 3: Arrow keys in the grid

**Files:**
- Modify: `src/app.rs` (NavKey routing for `Grid`, `GridScroll.width`, `GridScrolled`)
- Modify: `src/ui/results.rs` (`pub(crate) fn column_widths`, `pub(crate) const ROW_HEIGHT`, `NUMBER_WIDTH`)
- Test: `tests/keyboard_app.rs`

**Interfaces:**
- Consumes: `ActivePane`, `NavKey` (Task 1).
- Produces: `GridScroll { x, y, height, width }` (new `width`, filled from the viewport bounds in `GridScrolled`).

- [ ] **Step 1: Write failing tests**:
  - `first_arrow_selects_the_top_left_cell`: pane Grid, no selection, ArrowDown → selection anchor = focus = (0,0).
  - `arrows_move_the_cell_and_stop_at_the_edges`: from (0,0): Right → (0,1); Right → (0,1); Down ×5 → (2,1); Up → (1,1); Left ×3 → (1,0).
  - `shift_arrow_extends_from_the_anchor`: from (0,0), shift+Down, shift+Right → anchor (0,0), focus (1,1).
  - `arrow_after_a_new_result_starts_again`: select (2,1), new `QueryDone` → ArrowDown → (0,0).
  - `arrows_do_nothing_when_the_navigator_is_active`: pane Navigator, ArrowDown → grid selection unchanged (`None`).
  - `moving_below_the_viewport_scrolls`: `GridScrolled` with height 48 (2 rows), move to row 2 → `q.scroll.y == 2*24 + 24 - 48` (focus row bottom aligned); returned task is not checked.
- [ ] **Step 2: Run** `cargo test --test keyboard_app` — Expected: the new tests FAIL.
- [ ] **Step 3: Implement**: plain arrow sets anchor = focus = new cell, shift moves focus only, `dragging: false`. Scroll into view: if the focus row is above/below `scroll.y..scroll.y+height` (or column outside `x..x+width`, using `NUMBER_WIDTH` + column widths), compute the new offset, store it in `q.scroll`, and return `operation::scroll_to(grid_body_id(tab), ..)` plus the header `scroll_to` for x (same as `GridScrolled`). Height/width 0 (never scrolled): do not scroll.
- [ ] **Step 4: Run** `cargo test` — Expected: PASS; clippy clean.
- [ ] **Step 5: Commit** `Move through the result grid with the arrow keys`.

### Task 4: Arrow keys and Enter in the navigator

**Files:**
- Modify: `src/app.rs` (NavKey routing for `Navigator`, `navigator_nodes`)
- Modify: `src/ui/navigator.rs` (scrollable id + on_scroll, scroll into view)
- Test: `tests/keyboard_app.rs`

**Interfaces:**
- Produces: `pub fn navigator_nodes(&self) -> Vec<Node>` — the nodes in view order: each connection (config order); when expanded and connected with databases `Ready`, its databases; when a database is expanded with tables `Ready`, its tables. Busy/error/note rows are not nodes.

- [ ] **Step 1: Write failing tests** (connection "Shop" connected via `Response::Connected`, `Response::Databases` with `["a","b"]`, `a` expanded with tables `t1,t2` via `Response::Tables` — use the real response names in `src/worker.rs`):
  - `navigator_nodes_follow_the_tree`: `[Conn, Db a, Table a.t1, Table a.t2, Db b]`.
  - `down_and_up_move_the_selection`: nothing selected, Down → Conn; Down → Db a; Up → Conn; Up → Conn.
  - `right_expands_then_enters_left_collapses_then_leaves`: on Db b: Right → `b` expanded (load requested); on Db a (expanded): Right → Table a.t1; Left → Db a; Left → `a` collapsed.
  - `enter_on_a_table_opens_its_data`: on Table a.t1, Enter → a data tab for `a`.`t1` is active, pane still Navigator.
  - `enter_on_a_database_toggles_it`.
  - `down_skips_a_connecting_connection_children`: expanded connection in `Connecting` → its only node is itself.
- [ ] **Step 2: Run** `cargo test --test keyboard_app` — Expected: new tests FAIL.
- [ ] **Step 3: Implement**: Up/Down via `navigator_nodes`, Right/Left/Enter via existing `toggle`/`select`/`Action::OpenData`. Scroll into view: give the navigator scrollable an id and `on_scroll` (store offset/height), compute the selected row's y from the rows the view builds before it (row height `ROW_HEIGHT` in `navigator.rs` for tree rows; busy/note/error rows as the view builds them), and `scroll_to` when outside the viewport.
- [ ] **Step 4: Run** `cargo test` — Expected: PASS; clippy clean.
- [ ] **Step 5: Commit** `Move through the navigator with the arrow keys and Enter`.

### Task 5: Tab indents in the SQL editor

**Files:**
- Modify: `src/ui/tabs.rs` (`editor` key binding)
- Test: in `src/ui/tabs.rs` (iced_test)

- [ ] **Step 1: Write failing test** `tab_in_the_editor_indents_and_is_captured`: build the SQL tab view in a simulator, click into the editor, press Tab → status `Captured`, and the produced `Message::Editor` actions applied to the content give text `"    "`. Shift+Tab → status `Ignored` (pane move handled by the app).
- [ ] **Step 2: Run** `cargo test --lib tab_in_the_editor` — Expected: FAIL.
- [ ] **Step 3: Implement**: in `key_binding`, Tab without modifiers → `Binding::Sequence(vec![Binding::Insert(' '); 4])`.
- [ ] **Step 4: Run** `cargo test` — Expected: PASS; clippy clean. Update `README.md` keyboard section (Tab/Shift+Tab panes, arrows in grid and navigator, Tab indents in editor, Esc leaves it).
- [ ] **Step 5: Commit** `Indent with Tab in the SQL editor`.
