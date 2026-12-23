# Guard against UPDATE and DELETE without WHERE — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Before SQL from the SQL editor runs, warn about `UPDATE` and `DELETE` statements without a `WHERE` of their own and let the user cancel or run anyway, on every connection.

**Architecture:** Detection is a pure function on the existing tokenizer in `datadam-core::domain::sql`. The run rule `decide_run` in `datadam-core::usecase::run` returns `Confirm` with the unbounded statements on any connection that allows writes. The app stores them in `PendingRun` and the existing confirm dialog shows a warning.

**Tech Stack:** Rust 2024 workspace, iced 0.14, iced_test simulator.

**Spec:** `docs/superpowers/specs/2026-12-23-unbounded-write-guard-design.md`

## Global Constraints

- The rule lives in `datadam-core` with unit tests; the app only shows it (ARCHITECTURE.md invariant 4).
- No new dependency in any crate.
- Read-only connections: unchanged (`Refuse` wins).
- Out of scope: `TRUNCATE`, `DROP`; no setting to switch the guard off; data-viewer row edits are untouched.
- `cargo test --workspace` and `cargo clippy --workspace --all-targets` green after every task (the existing `block v0.1.6` future-incompat note is expected).
- Commits end with `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`.

## Review Focus

1. **A column named `where` in backticks** (`UPDATE t SET \`where\` = 1`) is a quoted identifier, not a keyword: still flagged. Test in Task 1.
2. **A script mixing bounded and unbounded writes** on a normal connection: the dialog lists only the unbounded ones; bounded writes alone run without a dialog. Tests in Task 2.
3. **Running only part of a statement** (selecting just `UPDATE t SET a = 1` of a multi-line statement that has a `WHERE` on the next line): what is picked is what is checked, so it is flagged. Test in Task 2.
4. **Escape and Cancel** close the dialog and send nothing, on a normal connection as on a cautious one. Test in Task 2.
5. **Mixed case and extra whitespace/comments before the keyword** (`  /* x */ delete\nFROM t`): flagged. Test in Task 1.

---

### Task 1: Detect UPDATE and DELETE without a top-level WHERE

**Files:**
- Modify: `crates/datadam-core/src/domain/sql.rs` (new fn after `write_statements`, tests in its `tests` module)

**Interfaces:**
- Produces: `pub fn unbounded_writes(sql: &str) -> Vec<&str>` — the statements of `sql`, split as `write_statements` does (`split_statements` ranges), that are `UPDATE` or `DELETE` without a `WHERE` at parenthesis depth 0. Returned slices are the same as `write_statements` would return for them.

- [ ] **Step 1: Write the failing tests** in `sql.rs`'s `tests` module:

```rust
#[test]
fn unbounded_writes_are_found() {
    for s in [
        "UPDATE t SET a = 1",
        "delete from t",
        "  /* x */ delete\nFROM t",
        "DELETE FROM t LIMIT 10",
        "DELETE FROM t ORDER BY id LIMIT 10",
        "UPDATE t SET a = (SELECT b FROM u WHERE id = 1)",
        "UPDATE t SET a = 'where'",
        "UPDATE t SET a = 1 -- WHERE id = 1",
        "UPDATE t SET `where` = 1",
        "DELETE t1 FROM t1 JOIN t2 ON t1.id = t2.id",
        "WITH x AS (SELECT 1) DELETE FROM t",
    ] {
        assert_eq!(unbounded_writes(s), vec![s.trim()], "{s:?}");
    }
}

#[test]
fn bounded_and_other_statements_are_not() {
    for s in [
        "UPDATE t SET a = 1 WHERE id = 1",
        "DELETE FROM t WHERE id = 1",
        "UPDATE t1 JOIN t2 ON t1.id = t2.id SET t1.a = 1 WHERE t2.b = 2",
        "WITH x AS (SELECT 1) DELETE FROM t WHERE id IN (SELECT * FROM x)",
        "INSERT INTO t VALUES (1) ON DUPLICATE KEY UPDATE a = 1",
        "REPLACE INTO t VALUES (1)",
        "SELECT * FROM t FOR UPDATE",
        "SELECT * FROM t",
        "",
    ] {
        assert!(unbounded_writes(s).is_empty(), "{s:?}");
    }
}

#[test]
fn only_the_unbounded_statements_of_a_script() {
    let script = "UPDATE t SET a = 1 WHERE id = 1; DELETE FROM u; SELECT 1; UPDATE v SET b = 2";
    assert_eq!(unbounded_writes(script), vec!["DELETE FROM u", "UPDATE v SET b = 2"]);
}
```

(If `split_statements` keeps a different trim than `s.trim()` for the leading-comment case, compare against what `write_statements(s)` returns instead; the point is the same slice.)

- [ ] **Step 2: Run to verify they fail**

Run: `cargo test -p datadam-core unbounded`
Expected: FAIL to compile, "cannot find function `unbounded_writes`".

- [ ] **Step 3: Implement `unbounded_writes`**

Per statement from `split_statements`: walk `tokenize(stmt)`, skip `Whitespace`, `Comment`, `String` and `QuotedIdent` tokens; track depth on `Punct` `(` / `)`; collect the uppercased `Keyword`/`Word` tokens seen at depth 0. The statement's kind is the first depth-0 word; if that is `WITH`, the kind is the first later depth-0 word among `SELECT`, `INSERT`, `REPLACE`, `UPDATE`, `DELETE` (a CTE body is in parentheses, so its words are at depth > 0). Flag the statement when the kind is `UPDATE` or `DELETE` and no depth-0 word is `WHERE`.

- [ ] **Step 4: Run to verify they pass**

Run: `cargo test -p datadam-core`
Expected: PASS, all core tests.

- [ ] **Step 5: Commit**

```bash
git add crates/datadam-core/src/domain/sql.rs
git commit -m "Find UPDATE and DELETE statements without a WHERE"
```

---

### Task 2: Ask before running them, on every connection

**Files:**
- Modify: `crates/datadam-core/src/usecase/run.rs` (`RunDecision::Confirm`, `decide_run`, tests)
- Modify: `crates/datadam/src/app/state.rs:454` (`PendingRun` gains `unbounded`)
- Modify: `crates/datadam/src/app/query.rs:121-150` (fill `unbounded`)
- Modify: `crates/datadam/src/app/message.rs:143` (doc: no longer cautious-only)
- Create: `crates/datadam/tests/run_guard_app.rs`

**Interfaces:**
- Consumes: `sql::unbounded_writes(sql: &str) -> Vec<&str>` (Task 1).
- Produces: `RunDecision::Confirm { writes: Vec<String>, unbounded: Vec<String> }`; `PendingRun { …, pub unbounded: Vec<String> }`.
  - Normal mode, unbounded present → `Confirm { writes: unbounded.clone(), unbounded }`.
  - Cautious mode, writes present → `Confirm { writes: all writes, unbounded }` (`unbounded` may be empty).
  - Read-only with writes → `Refuse` as today. Reads, and bounded writes on normal → `Run`.

- [ ] **Step 1: Write the failing core tests** in `run.rs` (update `cautious_asks_with_the_writing_statements` to the new field):

```rust
#[test]
fn normal_asks_before_a_write_without_where() {
    assert_eq!(
        decide_run(ConnectionMode::Normal, "UPDATE t SET a = 1 WHERE id = 1; DELETE FROM t"),
        RunDecision::Confirm {
            writes: vec!["DELETE FROM t".into()],
            unbounded: vec!["DELETE FROM t".into()],
        }
    );
}

#[test]
fn normal_runs_writes_with_where() {
    assert_eq!(decide_run(ConnectionMode::Normal, WRITE), RunDecision::Run);
}

#[test]
fn cautious_asks_once_and_names_the_unbounded() {
    assert_eq!(
        decide_run(ConnectionMode::Cautious, "UPDATE t SET a = 1 WHERE id = 1; DELETE FROM t"),
        RunDecision::Confirm {
            writes: vec!["UPDATE t SET a = 1 WHERE id = 1".into(), "DELETE FROM t".into()],
            unbounded: vec!["DELETE FROM t".into()],
        }
    );
}

#[test]
fn read_only_still_refuses() {
    assert_eq!(
        decide_run(ConnectionMode::ReadOnly, "DELETE FROM t"),
        RunDecision::Refuse { statement: "DELETE FROM t".into() }
    );
}
```

- [ ] **Step 2: Write the failing app tests** in `crates/datadam/tests/run_guard_app.rs`. Reuse the `app()` / `connected()` pattern of `tests/keyboard_app.rs` (copy the two helpers; a new `ConnectionConfig` is `Normal`). Open a SQL tab with `Message::Do(Action::OpenSql { conn, database: None, sql })` and run with `Message::Run { tab, script: true }`.

```rust
#[test]
fn a_delete_without_where_waits_for_confirmation() {
    let (mut app, tab) = sql_tab("DELETE FROM t");
    let _ = app.update(Message::Run { tab, script: true });
    let pending = app.confirm_run.as_ref().expect("asks first");
    assert_eq!(pending.unbounded, vec!["DELETE FROM t".to_string()]);
    assert!(!running(&app, tab));
    let _ = app.update(Message::ConfirmRun);
    assert!(app.confirm_run.is_none());
    assert!(running(&app, tab));
}

#[test]
fn a_write_with_where_runs_at_once() {
    let (mut app, tab) = sql_tab("DELETE FROM t WHERE id = 1");
    let _ = app.update(Message::Run { tab, script: true });
    assert!(app.confirm_run.is_none());
    assert!(running(&app, tab));
}

#[test]
fn cancel_and_escape_send_nothing() {
    for close in [Message::CancelRun, Message::Escape] {
        let (mut app, tab) = sql_tab("UPDATE t SET a = 1");
        let _ = app.update(Message::Run { tab, script: true });
        let _ = app.update(close);
        assert!(app.confirm_run.is_none());
        assert!(!running(&app, tab));
    }
}

#[test]
fn a_selected_first_line_is_checked_on_its_own() {
    // The user selected only the first line of a statement whose WHERE is on the next.
    let (mut app, tab) = sql_tab("UPDATE t SET a = 1");
    let _ = app.update(Message::Run { tab, script: false });
    assert!(app.confirm_run.is_some());
}
```

`running(app, tab)` = `app.tab(tab).unwrap().kind.query().unwrap().running`. (The selection case is covered by the rule itself: `run_sql` checks exactly what `sql_to_run` picked; the test pins that the statement-under-cursor path goes through the guard too.)

- [ ] **Step 3: Run to verify they fail**

Run: `cargo test -p datadam-core run:: && cargo test -p datadam --test run_guard_app`
Expected: FAIL to compile on the missing `unbounded` field.

- [ ] **Step 4: Implement** the new `Confirm` shape and `decide_run` rule in `run.rs`; add `pub unbounded: Vec<String>` to `PendingRun`; destructure and store it in `query.rs`'s `RunDecision::Confirm` arm; update the `ConfirmRun` doc comment in `message.rs` to "Run the SQL in `App::confirm_run` (after the user confirmed)".

- [ ] **Step 5: Run to verify they pass**

Run: `cargo test --workspace`
Expected: PASS, all tests.

- [ ] **Step 6: Commit**

```bash
git add crates/datadam-core/src/usecase/run.rs crates/datadam/src/app crates/datadam/tests/run_guard_app.rs
git commit -m "Ask before running UPDATE or DELETE without a WHERE"
```

---

### Task 3: Show the warning in the confirm dialog

**Files:**
- Modify: `crates/datadam/src/ui/mod.rs:315-368` (`confirm_run`)
- Modify: `crates/datadam/tests/run_guard_app.rs` (simulator tests)
- Modify: `README.md` (Connection modes bullet)

**Interfaces:**
- Consumes: `PendingRun::unbounded` (Task 2).

- [ ] **Step 1: Write the failing simulator tests** in `run_guard_app.rs`, using `iced_test::Simulator::with_size(datadam::ui::style::settings(), (1280.0, 800.0), app.view())` as `keyboard_app.rs` does:

```rust
#[test]
fn the_dialog_warns_about_every_row() {
    let (mut app, tab) = sql_tab("DELETE FROM t");
    let _ = app.update(Message::Run { tab, script: true });
    let mut ui = simulator(&app);
    assert!(ui.find("Change every row?").is_ok());
    assert!(ui.find("DELETE FROM t").is_ok());
}

#[test]
fn a_cautious_write_with_where_keeps_the_usual_title() {
    let (mut app, tab) = sql_tab_with_mode("DELETE FROM t WHERE id = 1", ConnectionMode::Cautious);
    let _ = app.update(Message::Run { tab, script: true });
    let mut ui = simulator(&app);
    assert!(ui.find("Change data?").is_ok());
    assert!(ui.find("Change every row?").is_err());
}
```

`sql_tab_with_mode` sets `c.mode` before `app.config.upsert(c)`; `sql_tab` calls it with `Normal`.

- [ ] **Step 2: Run to verify they fail**

Run: `cargo test -p datadam --test run_guard_app`
Expected: FAIL: `the_dialog_warns_about_every_row` does not find "Change every row?".

- [ ] **Step 3: Implement the warning in `confirm_run`.** When `run.unbounded` is not empty: title "Change every row?"; a `caution_note` reading "No WHERE: these statements change or delete every row in their table." (singular "This statement changes or deletes every row in its table." for one); the unbounded statements listed in the same mono style and `CONFIRM_RUN_SHOWN` truncation as the write list. On a cautious connection, when `writes` holds more than the unbounded ones, keep the existing "You are about to change data on {name}." note and write list below the warning. When `unbounded` is empty the dialog is exactly as today. Buttons unchanged.

- [ ] **Step 4: Update `README.md`**, Connection modes bullet: add a sentence: "On every connection, an `UPDATE` or `DELETE` without a `WHERE` asks for confirmation first, because it hits every row of its table."

- [ ] **Step 5: Run everything**

Run: `cargo test --workspace && cargo clippy --workspace --all-targets`
Expected: PASS; clippy clean apart from the `block v0.1.6` note.

- [ ] **Step 6: Commit**

```bash
git add crates/datadam/src/ui/mod.rs crates/datadam/tests/run_guard_app.rs README.md
git commit -m "Warn in the run dialog when a statement has no WHERE"
```
