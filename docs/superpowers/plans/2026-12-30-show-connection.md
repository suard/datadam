# Show Connection Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** In every tab and every window that changes data you can read which connection, database and server it is; a new connection to a server elsewhere starts *Cautious*.

**Architecture:** One bar in `center_pane`, fed by one function that describes a tab's place from the saved config. The windows use the same description. The suggestion lives in the connection dialog; what counts as "this computer" is a pure function in `datadam-core`.

**Tech Stack:** Rust 2024, iced 0.14, mysql_async.

**Spec:** `docs/superpowers/specs/2026-12-30-show-connection-design.md`

## Global Constraints

- The mode is always there in words, never only as a colour: `⚠ Cautious`, `🔒 Read only`; *Normal* has no word.
- The connection's name may be shortened with `…`, never dropped; the mode is never shortened.
- No new question, button or step in a window that changes data.
- Everything readable in light and dark, and reachable at 800 × 500.
- Hint text, exactly: "Reads and writes, but asks before changing data. Suggested because this server is not on your own computer."
- No network lookup to decide whether a host is this computer. No new dependency. `connections.json` keeps its format.

## Review Focus

- Two PostgreSQL connections to one server that differ only in database, also without a name (Task 2, `two_databases_on_one_server_differ`).
- MySQL tab with "(none)" chosen while the session is in another database (Task 3, `a_typed_use_is_shown`).
- A very long connection or table name, in the bar, a tab and "Delete row?" (Task 2, `long_names_keep_the_connection_and_the_buttons`).
- Typing a host letter by letter: the mode follows, and a choice made by hand is never undone (Task 1, `a_choice_is_never_undone`).
- A connection renamed or changed to *Cautious* while its tabs are open (Task 2, `a_changed_connection_shows_at_once`).

---

### Task 1: Suggest *Cautious*

**Files:**
- Modify: `crates/datadam-core/src/domain/connection.rs`, `crates/datadam/src/ui/connection_dialog.rs`, `crates/datadam/src/ui/focus.rs`, `README.md`
- Modify: `crates/datadam-core/src/{ports,testing}.rs`, `crates/datadam-mysql/src/lib.rs`, `crates/datadam-postgres/src/` (the new `Session` call)

**Interfaces — produces:**
- `pub fn is_this_computer(host: &str) -> bool` in `datadam_core::domain`
- `Session::current_database(&self) -> Result<Option<String>, DbError>`: `SELECT DATABASE()` on that session for MySQL and MariaDB; `current_schema()` for PostgreSQL. Task 3 uses it.

- [ ] **Step 1: Failing tests.** `is_this_computer`: true for ``, `localhost`, ` LocalHost `, `db.localhost`, `127.0.0.1`, `127.8.9.1`, `::1`, `[::1]`, `/tmp/mysql.sock`; false for `localhost.example.com`, `127.example.com`, `10.0.0.1`, `192.168.1.5`, `mymac.local`, `db`, `0.0.0.0`.
- [ ] **Step 2: Failing tests for the dialog:** `a_remote_host_suggests_cautious` (with the hint), `a_local_host_goes_back_to_normal`, `a_choice_is_never_undone` (click, arrow key, click on the mode already on, Space on it; then type a remote host and a local one), `another_type_is_no_choice`, `an_existing_connection_gets_no_suggestion`, `the_buttons_stay_in_view` (800 × 500, each mode, with a failed test's long error too).
- [ ] **Step 3: Implement.** `focus::choice` also sends `on_choose(selected)` for Space; check its other uses. The form scrolls, Test, Save and Cancel do not; a field that gets the keyboard is scrolled into view.
- [ ] **Step 4: `current_database`**, test first, against a real MySQL, MariaDB and PostgreSQL as the crates' other server tests: before any choice, after `USE`, after running with a database.
- [ ] **Step 5: README** (modes: the suggestion, and that a tunnel looks local). All checks, commit.

### Task 2: The bar, the tabs and the windows

**Files:**
- Create: `crates/datadam/src/ui/place.rs` (the description of a place, the bar, the shortening)
- Modify: `crates/datadam-core/src/domain/connection.rs`, `crates/datadam/src/ui/{mod,tabs,row_editor,style}.rs`, `crates/datadam/src/app/{actions,data,mod,responses,transactions}.rs`, `README.md`
- Test: `crates/datadam/tests/place_app.rs`

**Interfaces — produces:**
- `ConnectionConfig::server_database(&self) -> Option<&str>`: for PostgreSQL the set database, else the user; for MySQL and MariaDB `None`.
- `ConnectionConfig::server(&self) -> String`: `host:port`, or `shop on host:port` with a `server_database`.
- `App::tab_label(&self, tab: &Tab) -> String`: `title · name`, for the log, messages and questions.
- `Place { driver, connection, path: Vec<String>, server: String, mode }` and `App::place(&self, tab: &Tab) -> Place`. Task 3 changes only what the path of an SQL tab is.

**Decisions:**
- Path: MySQL data and structure `[database, table]`; PostgreSQL `[server_database, schema, table]`; SQL the chosen database or schema (PostgreSQL after the server database); relations the table of the starting row, as a data tab.
- The bar has `host:port`; the database is in its path. Windows use `server()`.
- An SQL tab's title is `SQL`.

- [ ] **Step 1: Failing tests** in `place_app.rs`, on what is on screen: the bar for each kind of tab in each mode and both kinds of server; the four tests that Review Focus names for this task; `an_sql_tab_has_the_name_once`; `log_messages_and_questions_name_the_connection` (failed commit, rollback on quit with tabs of two connections); `every_window_names_the_connection` (add, duplicate, edit, delete, "Change data?", "Change every row?", in *Normal* and *Cautious*; on *Cautious* the name once); `a_shortened_text_has_a_tooltip`, and an unshortened one has none; `the_badges_in_the_toolbars_are_gone`.
- [ ] **Step 2: Implement**, using `text_width::shorten`; no measuring of all tabs' texts at each frame without the cache that is there.
- [ ] **Step 3: README** (a sentence on the bar). All checks, commit.

### Task 3: The real database of an SQL tab (after 1 and 2)

**Files:** `crates/datadam/src/worker.rs`, `crates/datadam/src/app/{state,query,responses}.rs`, `crates/datadam/src/ui/place.rs`, `crates/datadam/tests/place_app.rs`

**Decisions:** only for MySQL and MariaDB with "(none)" chosen; asked in the same worker request after the run, also after a run that failed; never opens a session for it. Before the first run: the database from the settings. The answer belongs to the session: a session that was replaced or closed gives the settings' database again.

- [ ] **Step 1: Failing tests:** `a_typed_use_is_shown`, `none_after_a_choice_shows_where_the_session_still_is`, `no_database_says_so` (`no database`), `a_failed_question_is_no_error_of_the_run` (`database unknown`, result shown), `a_new_session_starts_over`, `with_a_database_chosen_nothing_is_asked`, `postgres_is_not_asked`.
- [ ] **Step 2: Implement. All checks, commit.**

## After all three

Merge, whole-branch review, QA in the real app with pictures in light and dark, at 800 × 500 and larger, on PostgreSQL, MySQL and MariaDB.
