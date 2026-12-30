//! Transactions per SQL tab (manual-commit mode), driven through
//! `App::update` with worker responses fed in directly.

use std::sync::Arc;

use datadam::app::{Action, App, Message, SqlTab, TabKind};
use datadam::worker::{Response, TabId};
use datadam_core::domain::{
    ConnId, ConnectionConfig, ConnectionMode, Dialect, DriverKind, ServerInfo,
};
use datadam_core::ports::Ports;
use datadam_core::testing::{FakeConnector, FakeDatabase, failure, script};
use datadam_core::usecase::transaction::CommitMode;

mod window;
use window::app_with;

/// A connected app in `mode` with a SQL tab holding `sql`.
fn sql_tab_with_mode(sql: &str, mode: ConnectionMode) -> (App, u64) {
    let mut app = app_with(datadam_core::testing::ports());
    let mut c = ConnectionConfig::new(DriverKind::MariaDb);
    c.name = "Shop".into();
    c.password = "secret".into();
    c.mode = mode;
    let id = c.id;
    app.config.upsert(c);
    let _ = app.update(Message::Worker(Response::Connected(
        id,
        Ok(ServerInfo {
            version: "11.4.5-MariaDB".into(),
            flavor: DriverKind::MariaDb,
        }),
    )));
    let _ = app.update(Message::Do(Action::OpenSql {
        conn: id,
        database: None,
        sql: sql.into(),
    }));
    let tab = app.active_tab.unwrap();
    (app, tab)
}

fn sql_tab(sql: &str) -> (App, u64) {
    sql_tab_with_mode(sql, ConnectionMode::Normal)
}

fn sql(app: &App, tab: u64) -> &SqlTab {
    match &app.tab(tab).expect("tab").kind {
        TabKind::Sql(s) => s,
        _ => panic!("not a SQL tab"),
    }
}

fn conn(app: &App, tab: u64) -> u64 {
    app.tab(tab).unwrap().conn
}

/// Runs the whole editor and feeds back a successful result for `sql`.
fn run_ok(app: &mut App, tab: u64, sql: &str) {
    let _ = window::run_sql(app, tab, true);
    let _ = app.update(Message::Worker(Response::QueryDone {
        tab,
        sql: script(Dialect::MySql, sql),
        result: Ok(vec![].into()),
        lost_session: false,
        in_transaction: None,
        session_database: None,
    }));
}

/// Replaces the editor's text, as typing would.
fn set_editor(app: &mut App, tab: u64, text: &str) {
    use iced::widget::text_editor::{Action, Edit};
    let _ = app.update(Message::Editor(tab, Action::SelectAll));
    let _ = app.update(Message::Editor(
        tab,
        Action::Edit(Edit::Paste(std::sync::Arc::new(text.to_string()))),
    ));
}

/// A tab whose last run opened a transaction with one write.
fn open_transaction() -> (App, u64) {
    let (mut app, tab) = sql_tab("UPDATE t SET a = 1 WHERE id = 1");
    run_ok(&mut app, tab, "UPDATE t SET a = 1 WHERE id = 1");
    assert!(sql(&app, tab).tx.open);
    (app, tab)
}

#[test]
fn a_new_tab_is_in_manual_commit_mode() {
    let (app, tab) = sql_tab("SELECT 1");
    assert_eq!(sql(&app, tab).commit_mode, CommitMode::Manual);
}

#[test]
fn a_write_in_manual_mode_opens_a_transaction() {
    let (mut app, tab) = sql_tab("UPDATE t SET a = 1 WHERE id = 1");
    let _ = window::run_sql(&mut app, tab, true);
    assert!(sql(&app, tab).began, "asks the worker to begin first");
    let _ = app.update(Message::Worker(Response::QueryDone {
        tab,
        sql: script(Dialect::MySql, "UPDATE t SET a = 1 WHERE id = 1"),
        result: Ok(vec![].into()),
        lost_session: false,
        in_transaction: None,
        session_database: None,
    }));
    let s = sql(&app, tab);
    assert!(s.tx.open);
    assert_eq!(s.tx.statements, 1);
    assert!(!s.began);
}

#[test]
fn a_read_opens_nothing() {
    let (mut app, tab) = sql_tab("SELECT * FROM t");
    let _ = window::run_sql(&mut app, tab, true);
    assert!(!sql(&app, tab).began);
}

#[test]
fn auto_commit_mode_opens_nothing() {
    let (mut app, tab) = sql_tab("UPDATE t SET a = 1 WHERE id = 1");
    let _ = app.update(Message::ToggleCommitMode(tab));
    assert_eq!(sql(&app, tab).commit_mode, CommitMode::Auto);
    run_ok(&mut app, tab, "UPDATE t SET a = 1 WHERE id = 1");
    assert!(!sql(&app, tab).tx.open);
}

#[test]
fn the_mode_does_not_change_while_a_transaction_is_open() {
    let (mut app, tab) = open_transaction();
    let _ = app.update(Message::ToggleCommitMode(tab));
    assert_eq!(sql(&app, tab).commit_mode, CommitMode::Manual);
}

#[test]
fn a_read_only_connection_opens_nothing() {
    let (mut app, tab) = sql_tab_with_mode("SELECT 1", ConnectionMode::ReadOnly);
    let _ = window::run_sql(&mut app, tab, true);
    assert!(!sql(&app, tab).began);
}

#[test]
fn commit_ends_the_transaction_once_the_server_confirms() {
    let (mut app, tab) = open_transaction();
    let _ = app.update(Message::EndTransaction { tab, commit: true });
    assert_eq!(sql(&app, tab).ending, Some(true));
    assert!(
        sql(&app, tab).tx.open,
        "still open until the server answers"
    );
    let _ = app.update(Message::Worker(Response::TransactionEnded {
        tab,
        commit: true,
        result: Ok(()),
        in_transaction: None,
        lost_session: false,
    }));
    assert!(!sql(&app, tab).tx.open);
    assert_eq!(sql(&app, tab).ending, None);
}

#[test]
fn a_failed_rollback_keeps_the_transaction() {
    let (mut app, tab) = open_transaction();
    let _ = app.update(Message::EndTransaction { tab, commit: false });
    let _ = app.update(Message::Worker(Response::TransactionEnded {
        tab,
        commit: false,
        result: Err("lock wait timeout".into()),
        in_transaction: None,
        lost_session: false,
    }));
    assert!(sql(&app, tab).tx.open);
}

#[test]
fn ddl_reports_the_implicit_commit() {
    let (mut app, tab) = open_transaction();
    let ddl = "ALTER TABLE t ADD c INT";
    set_editor(&mut app, tab, ddl);
    run_ok(&mut app, tab, ddl);
    assert!(!sql(&app, tab).tx.open);
    assert!(
        app.log
            .iter()
            .any(|l| l.contains("committed the open transaction")),
        "{:?}",
        app.log
    );
}

#[test]
fn a_lost_session_ends_the_transaction() {
    let (mut app, tab) = open_transaction();
    let _ = window::run_sql(&mut app, tab, true);
    let _ = app.update(Message::Worker(Response::QueryDone {
        tab,
        sql: script(Dialect::MySql, "UPDATE t SET a = 1 WHERE id = 1"),
        result: Err(failure(&script(Dialect::MySql, ""), "connection lost")),
        lost_session: true,
        in_transaction: None,
        session_database: None,
    }));
    assert!(!sql(&app, tab).tx.open);
    assert!(
        app.log.iter().any(|l| l.contains("rolled back")),
        "{:?}",
        app.log
    );
}

#[test]
fn closing_a_tab_with_an_open_transaction_asks_first() {
    let (mut app, tab) = open_transaction();
    let _ = app.update(Message::Do(Action::CloseTab(tab)));
    assert!(app.confirm_discard.is_some());
    assert!(app.tab(tab).is_some());
    let _ = app.update(Message::CancelDiscard);
    assert!(app.confirm_discard.is_none());
    assert!(app.tab(tab).is_some());

    let _ = app.update(Message::Do(Action::CloseTab(tab)));
    let _ = app.update(Message::ConfirmDiscard);
    assert!(app.confirm_discard.is_none());
    assert!(app.tab(tab).is_none());
}

#[test]
fn closing_a_tab_without_a_transaction_does_not_ask() {
    let (mut app, tab) = sql_tab("SELECT 1");
    let _ = app.update(Message::Do(Action::CloseTab(tab)));
    assert!(app.confirm_discard.is_none());
    assert!(app.tab(tab).is_none());
}

#[test]
fn disconnecting_with_an_open_transaction_asks_first() {
    let (mut app, tab) = open_transaction();
    let id = conn(&app, tab);
    let _ = app.update(Message::Do(Action::Disconnect(id)));
    assert!(app.confirm_discard.is_some());
    let _ = app.update(Message::ConfirmDiscard);
    let _ = app.update(Message::Worker(Response::Disconnected(id)));
    assert!(!sql(&app, tab).tx.open);
}

#[test]
fn quitting_with_an_open_transaction_asks_first_and_escape_cancels() {
    let (mut app, tab) = open_transaction();
    let _ = app.update(Message::CloseRequested);
    assert!(app.confirm_discard.is_some());
    let _ = app.update(Message::Escape);
    assert!(app.confirm_discard.is_none());
    assert!(sql(&app, tab).tx.open);
}

fn simulator(app: &App) -> iced_test::Simulator<'_, Message> {
    iced_test::Simulator::with_size(datadam::ui::style::settings(), (1280.0, 800.0), app.view())
}

#[test]
fn the_toolbar_shows_the_mode_and_the_open_transaction() {
    let (app, _) = sql_tab("SELECT 1");
    let mut ui = simulator(&app);
    assert!(ui.find("Manual commit").is_ok());
    assert!(ui.find("Commit").is_err());

    let (app, _) = open_transaction();
    let mut ui = simulator(&app);
    assert!(ui.find("Uncommitted: 1").is_ok());
    assert!(ui.find("Commit").is_ok());
    assert!(ui.find("Rollback").is_ok());
}

/// Feeds back a finished run of `sql` with what the server said.
fn run_done(app: &mut App, tab: u64, sql: &str, ok: bool, in_transaction: Option<bool>) {
    let _ = app.update(Message::Worker(Response::QueryDone {
        tab,
        sql: script(Dialect::MySql, sql),
        result: if ok {
            Ok(Default::default())
        } else {
            Err(failure(&script(Dialect::MySql, sql), "failed"))
        },
        lost_session: false,
        in_transaction,
        session_database: None,
    }));
}

#[test]
fn closing_a_tab_during_its_first_write_asks_first() {
    let (mut app, tab) = sql_tab("UPDATE t SET a = 1 WHERE id = 1");
    let _ = window::run_sql(&mut app, tab, true);
    let _ = app.update(Message::Do(Action::CloseTab(tab)));
    assert!(app.confirm_discard.is_some());
}

#[test]
fn the_server_rolling_back_after_an_error_is_reported() {
    let (mut app, tab) = open_transaction();
    let w = "UPDATE t SET a = 2 WHERE id = 2";
    set_editor(&mut app, tab, w);
    let _ = window::run_sql(&mut app, tab, true);
    // A deadlock: InnoDB rolled back the whole transaction.
    run_done(&mut app, tab, w, false, Some(false));
    assert!(!sql(&app, tab).tx.open);
    assert!(
        app.log.iter().any(|l| l.contains("rolled back")),
        "{:?}",
        app.log
    );
}

#[test]
fn a_session_that_could_not_open_leaves_no_transaction() {
    let (mut app, tab) = sql_tab("UPDATE t SET a = 1 WHERE id = 1");
    let _ = window::run_sql(&mut app, tab, true);
    run_done(
        &mut app,
        tab,
        "UPDATE t SET a = 1 WHERE id = 1",
        false,
        Some(false),
    );
    assert!(!sql(&app, tab).tx.open);
    let _ = app.update(Message::ToggleCommitMode(tab));
    assert_eq!(sql(&app, tab).commit_mode, CommitMode::Auto);
}

#[test]
fn a_users_begin_in_auto_mode_shows_the_transaction() {
    let script = "BEGIN; UPDATE t SET a = 1 WHERE id = 1; UPDATE nope SET a = 1";
    let (mut app, tab) = sql_tab(script);
    let _ = app.update(Message::ToggleCommitMode(tab));
    let _ = window::run_sql(&mut app, tab, true);
    assert!(!sql(&app, tab).began);
    run_done(&mut app, tab, script, false, Some(true));
    assert!(sql(&app, tab).tx.open);
    let _ = app.update(Message::Do(Action::CloseTab(tab)));
    assert!(app.confirm_discard.is_some(), "asks before rolling it back");
}

#[test]
fn a_failed_commit_the_server_rolled_back_ends_the_transaction() {
    let (mut app, tab) = open_transaction();
    let _ = app.update(Message::EndTransaction { tab, commit: true });
    let _ = app.update(Message::Worker(Response::TransactionEnded {
        tab,
        commit: true,
        result: Err("Deadlock found".into()),
        in_transaction: Some(false),
        lost_session: false,
    }));
    assert!(!sql(&app, tab).tx.open);
    assert!(
        app.log.iter().any(|l| l.contains("rolled back")),
        "{:?}",
        app.log
    );
}

#[test]
fn the_mode_does_not_change_while_a_run_is_in_flight() {
    let (mut app, tab) = sql_tab("UPDATE t SET a = 1 WHERE id = 1");
    let _ = window::run_sql(&mut app, tab, true);
    let _ = app.update(Message::ToggleCommitMode(tab));
    assert_eq!(sql(&app, tab).commit_mode, CommitMode::Manual);
}

#[test]
fn a_transaction_without_changes_says_it_is_open() {
    let (mut app, tab) = sql_tab("BEGIN");
    run_ok(&mut app, tab, "BEGIN");
    assert!(sql(&app, tab).tx.open);
    let mut ui = simulator(&app);
    assert!(ui.find("Transaction open").is_ok());
    assert!(ui.find("Commit").is_ok());
}

/// Whether this is the answer to a run.
fn is_run_answer(message: &Message) -> bool {
    format!("{message:?}").contains("QueryDone")
}

/// Handles the answers, and those that follow, except the one to a run.
async fn answer_all(app: &mut App, task: iced::Task<Message>) -> Option<Message> {
    let mut held = None;
    let mut answers = window::run(task).await.messages;
    while !answers.is_empty() {
        let answer = answers.remove(0);
        if is_run_answer(&answer) {
            held = Some(answer);
        } else {
            answers.extend(window::run(app.update(answer)).await.messages);
        }
    }
    held
}

async fn answer_all_of(app: &mut App, answer: Message) {
    let task = app.update(answer);
    answer_all(app, task).await;
}

/// The answer of a run can still be under way when the connection closes.
#[tokio::test]
async fn an_answer_from_before_a_disconnect_says_nothing_of_a_transaction() {
    for reconnect in [false, true] {
        let db = Arc::new(FakeDatabase::default());
        let (mut app, conn, tab) = live_sql_tab(&db).await;
        let task = app.update(Message::Run { tab, script: true });
        let held = answer_all(&mut app, task).await.expect("the run");

        let _ = app.update(Message::Do(Action::Disconnect(conn)));
        let task = app.update(Message::ConfirmDiscard);
        answer_all(&mut app, task).await;
        if reconnect {
            let task = app.update(Message::Do(Action::RefreshDatabases(conn)));
            answer_all(&mut app, task).await;
        }
        let task = app.update(held);
        answer_all(&mut app, task).await;
        assert!(!sql(&app, tab).tx.open, "{reconnect}");
        assert!(!sql(&app, tab).query.running);

        db.executed.lock().unwrap().clear();
        let task = app.update(Message::Run { tab, script: true });
        let done = answer_all(&mut app, task).await.expect("the run");
        let _ = app.update(done);
        assert_eq!(*db.executed.lock().unwrap(), ["START TRANSACTION", WRITE]);
        assert!(sql(&app, tab).tx.open);
    }
}

/// A tab with [`WRITE`] on a connection to `db` that answers for real.
async fn live_sql_tab(db: &Arc<FakeDatabase>) -> (App, ConnId, TabId) {
    let mut app = app_with(Ports {
        connector: Arc::new(FakeConnector::to(db.clone())),
        ..datadam_core::testing::ports()
    });
    let mut c = ConnectionConfig::new(DriverKind::MariaDb);
    c.password = "secret".into();
    c.mode = ConnectionMode::Normal;
    let conn = c.id;
    app.config.upsert(c);
    // Opening it connects.
    let task = app.update(Message::Do(Action::OpenSql {
        conn,
        database: None,
        sql: WRITE.into(),
    }));
    answer_all(&mut app, task).await;
    let tab = app.active_tab.unwrap();
    (app, conn, tab)
}

/// A server can be slow to close, and the connection shows meanwhile: a second
/// answer to Disconnect would end what was begun after a reconnect.
#[tokio::test]
async fn only_one_disconnect_of_a_connection_is_under_way() {
    let db = Arc::new(FakeDatabase::default());
    let (mut app, conn, tab) = live_sql_tab(&db).await;
    let disconnect = Message::Do(Action::Disconnect(conn));

    let first = app.update(disconnect.clone());
    let second = app.update(disconnect.clone());
    assert!(window::run(second).await.messages.is_empty(), "sent again");
    assert!(app.conns[&conn].is_connected());

    answer_all(&mut app, first).await;
    assert!(!app.conns[&conn].is_connected());
    for _ in 0..2 {
        let task = app.update(Message::Run { tab, script: true });
        let done = answer_all(&mut app, task).await.expect("the run");
        answer_all_of(&mut app, done).await;
        assert!(sql(&app, tab).tx.open);
    }
    assert_eq!(
        *db.executed.lock().unwrap(),
        ["START TRANSACTION", WRITE, WRITE]
    );

    // After the answer, Disconnect works again.
    let _ = app.update(disconnect);
    let task = app.update(Message::ConfirmDiscard);
    answer_all(&mut app, task).await;
    assert!(!app.conns[&conn].is_connected());
}

/// Disconnect does not stop a connect, so the connection can come before or
/// after the answer to it. Either way Disconnect works on what there is then.
#[tokio::test]
async fn disconnecting_while_connecting_does_not_use_up_disconnect() {
    for connected_first in [false, true] {
        let db = Arc::new(FakeDatabase::default());
        let (mut app, conn, _) = live_sql_tab(&db).await;
        let disconnect = Message::Do(Action::Disconnect(conn));
        let task = app.update(disconnect.clone());
        answer_all(&mut app, task).await;

        let connecting = app.update(Message::Do(Action::Connect(conn)));
        let closing = app.update(disconnect.clone());
        let (one, other) = if connected_first {
            (connecting, closing)
        } else {
            (closing, connecting)
        };
        answer_all(&mut app, one).await;
        answer_all(&mut app, other).await;
        assert_eq!(app.conns[&conn].is_connected(), !connected_first);

        let task = app.update(Message::Do(Action::Connect(conn)));
        answer_all(&mut app, task).await;
        assert!(app.conns[&conn].is_connected());
        let task = app.update(disconnect);
        answer_all(&mut app, task).await;
        assert!(!app.conns[&conn].is_connected(), "{connected_first}");
    }
}

const WRITE: &str = "UPDATE t SET a = 1 WHERE id = 1";
