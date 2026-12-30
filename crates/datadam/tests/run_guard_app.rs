//! The guard for UPDATE and DELETE without WHERE, driven through
//! `App::update` with worker responses fed in directly.

use datadam::app::{Action, App, Message};
use datadam::worker::Response;
use datadam_core::domain::{ConnectionConfig, ConnectionMode, DriverKind, ServerInfo};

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

fn running(app: &App, tab: u64) -> bool {
    app.tab(tab).unwrap().kind.query().unwrap().running
}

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
        assert!(app.confirm_run.is_some());
        let _ = app.update(close);
        assert!(app.confirm_run.is_none());
        assert!(!running(&app, tab));
    }
}

/// Running the statement under the cursor (not the whole script) goes
/// through the guard too: what is picked is what is checked.
#[test]
fn the_statement_under_the_cursor_is_checked() {
    let (mut app, tab) = sql_tab("UPDATE t SET a = 1");
    let _ = app.update(Message::Run { tab, script: false });
    assert!(app.confirm_run.is_some());
}

#[test]
fn a_cautious_connection_asks_once() {
    let (mut app, tab) = sql_tab_with_mode(
        "UPDATE t SET a = 1 WHERE id = 1; DELETE FROM t",
        ConnectionMode::Cautious,
    );
    let _ = app.update(Message::Run { tab, script: true });
    let pending = app.confirm_run.as_ref().expect("asks first");
    assert_eq!(pending.writes.len(), 2);
    assert_eq!(pending.unbounded, vec!["DELETE FROM t".to_string()]);
}

fn simulator(app: &App) -> iced_test::Simulator<'_, Message> {
    iced_test::Simulator::with_size(datadam::ui::style::settings(), (1280.0, 800.0), app.view())
}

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

/// A cautious connection names the connection even when every write lacks
/// a WHERE.
#[test]
fn a_cautious_dialog_always_names_the_connection() {
    let (mut app, tab) = sql_tab_with_mode("DELETE FROM t", ConnectionMode::Cautious);
    let _ = app.update(Message::Run { tab, script: true });
    let mut ui = simulator(&app);
    assert!(ui.find("Change every row?").is_ok());
    assert!(ui.find("⚠ You are about to change data.").is_ok());
}
