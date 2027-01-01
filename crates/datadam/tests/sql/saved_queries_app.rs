//! Queries that are saved under a name: saving them, finding them and opening
//! them.

use datadam::app::{Action, App, DbChoice, Message, SavedIn, SqlTab, Tab, TabKind};
use datadam::worker::{Response, SessionDatabase, TabId};
use datadam_core::domain::{ConnId, Dialect, DriverKind};
use datadam_core::testing::script;
use iced::widget::text_editor::{Action as Edit, Edit as Change};

use crate::window::{Window, retype};

const SIZE: (f32, f32) = (1280.0, 800.0);
const DOT: &str = "•";

fn app() -> (App, ConnId) {
    let mut app = crate::window::app_with(datadam_core::testing::ports());
    app.motion.enabled = false;
    let conn = crate::window::connected(&mut app, DriverKind::MariaDb);
    (app, conn)
}

fn open(app: &mut App, conn: ConnId, database: Option<&str>, sql: &str) -> TabId {
    let _ = app.update(Message::Do(Action::OpenSql {
        conn,
        database: database.map(Into::into),
        sql: sql.into(),
    }));
    app.active_tab.unwrap()
}

fn tab(app: &App, id: TabId) -> &Tab {
    app.tab(id).unwrap()
}

fn sql(app: &App, id: TabId) -> &SqlTab {
    match &tab(app, id).kind {
        TabKind::Sql(sql) => sql,
        _ => panic!("no SQL tab"),
    }
}

fn type_sql(app: &mut App, id: TabId, text: &str) {
    for action in retype(text) {
        let _ = app.update(Message::Editor(id, action));
    }
}

/// The tab has this query, as if it was just saved.
fn has_query(app: &mut App, id: TabId, database: Option<&str>, text: &str) {
    let tab = app.tabs.iter_mut().find(|t| t.id == id).unwrap();
    tab.title = "Orders of today".into();
    let TabKind::Sql(s) = &mut tab.kind else {
        panic!("no SQL tab");
    };
    s.saved = Some(SavedIn {
        id: 1,
        name: "Orders of today".into(),
        conn: tab.conn,
        change: 1,
        text: text.into(),
        database: database.map(Into::into),
        elsewhere: false,
        deleted: false,
        chosen: s.database.clone(),
        default: None,
    });
}

/// A run ended with the session in this database.
fn ran(app: &mut App, tab: TabId, session: SessionDatabase) {
    let _ = app.update(Message::Worker(Response::QueryDone {
        tab,
        sql: script(Dialect::MySql, "SELECT 1"),
        result: Ok(vec![].into()),
        lost_session: false,
        in_transaction: None,
        session_database: Some(session),
    }));
}

// ---------------------------------------------------------------------------
// The tab
// ---------------------------------------------------------------------------

#[test]
fn a_tab_without_a_saved_query_has_nothing_to_save() {
    let (mut app, conn) = app();
    let id = open(&mut app, conn, None, "SELECT 1");
    type_sql(&mut app, id, "SELECT 2");
    assert!(!sql(&app, id).has_unsaved_query());
    let window = Window::new(app, SIZE);
    assert!(window.shows("SQL") && !window.shows(DOT));
}

#[test]
fn the_tab_has_the_name_and_a_dot_while_the_text_is_different() {
    let (mut app, conn) = app();
    let id = open(&mut app, conn, None, "SELECT 1");
    has_query(&mut app, id, None, "SELECT 1");
    let mut window = Window::new(app, SIZE);
    assert!(window.shows("Orders of today") && !window.shows(DOT));

    let typed = Edit::Edit(Change::Insert('x'));
    window.tell(Message::Editor(id, typed));
    assert!(sql(&window.app, id).has_unsaved_query());
    assert!(window.shows(DOT));

    window.tell(Message::UndoEdit {
        tab: id,
        redo: false,
    });
    assert!(!sql(&window.app, id).has_unsaved_query());
    assert!(!window.shows(DOT));
}

#[test]
fn another_database_is_a_change_too() {
    let (mut app, conn) = app();
    let id = open(&mut app, conn, Some("shop"), "SELECT 1");
    has_query(&mut app, id, Some("shop"), "SELECT 1");
    assert!(!sql(&app, id).has_unsaved_query());
    let choose = |app: &mut App, database: &str| {
        let choice = DbChoice(Some(database.into()));
        let _ = app.update(Message::SetDatabase(id, choice));
    };
    choose(&mut app, "stock");
    assert!(sql(&app, id).has_unsaved_query());
    choose(&mut app, "shop");
    assert!(!sql(&app, id).has_unsaved_query());
}

#[test]
fn a_typed_use_is_a_change_and_a_lost_session_is_not() {
    let (mut app, conn) = app();
    let id = open(&mut app, conn, None, "SELECT 1");
    has_query(&mut app, id, Some("stock"), "SELECT 1");
    for (session, changed) in [
        (SessionDatabase::In(Some("stock".into())), false),
        (SessionDatabase::In(Some("shop".into())), true),
        (SessionDatabase::Unknown, false),
        (SessionDatabase::In(None), false),
        (SessionDatabase::FromSettings, false),
    ] {
        ran(&mut app, id, session.clone());
        let found = sql(&app, id).has_unsaved_query();
        assert_eq!(found, changed, "{session:?}");
    }
}

#[test]
fn on_another_connection_only_the_text_counts() {
    let (mut app, conn) = app();
    let id = open(&mut app, conn, Some("copy"), "SELECT 1");
    has_query(&mut app, id, Some("shop"), "SELECT 1");
    let tab = app.tabs.iter_mut().find(|t| t.id == id).unwrap();
    if let TabKind::Sql(s) = &mut tab.kind {
        s.saved.as_mut().unwrap().elsewhere = true;
    }
    assert!(!sql(&app, id).has_unsaved_query());
    type_sql(&mut app, id, "SELECT 2");
    assert!(sql(&app, id).has_unsaved_query());
}
