//! Queries that are saved under a name: saving them, finding them and opening
//! them.

use std::sync::Arc;

use datadam::app::{
    Action, App, DbChoice, Message, SavedIn, SavedQueryMessage as Query, SqlTab, Tab, TabKind,
};
use datadam::worker::{Response, SessionDatabase, TabId};
use datadam_core::domain::{
    ConnId, ConnectionConfig, Dialect, DriverKind, QueryChange, SavedQuery,
};
use datadam_core::testing::{MemoryQueries, script};
use iced::keyboard::key::Named;
use iced::keyboard::{self, Key, Modifiers, key};
use iced::widget::text_editor::{Action as Edit, Edit as Change};
use iced::{Event, Task};

use crate::window::{Window, logged, retype, settle, settle_task};

const SIZE: (f32, f32) = (1280.0, 800.0);
const DOT: &str = "•";

fn app() -> (App, ConnId) {
    let (app, conn, _) = app_on(DriverKind::MariaDb);
    (app, conn)
}

/// With what it saves the queries in.
fn app_on(driver: DriverKind) -> (App, ConnId, Arc<MemoryQueries>) {
    let queries = Arc::new(MemoryQueries::default());
    let ports = datadam_core::ports::Ports {
        queries: queries.clone(),
        ..datadam_core::testing::ports()
    };
    let mut app = crate::window::app_with(ports);
    app.motion.enabled = false;
    let conn = crate::window::connected(&mut app, driver);
    (app, conn, queries)
}

/// Another connection in the same app, which is not open.
fn add_connection(app: &mut App, name: &str, driver: DriverKind) -> ConnId {
    let mut connection = ConnectionConfig::new(driver);
    connection.name = name.into();
    connection.password = "secret".into();
    let id = connection.id;
    app.config.upsert(connection);
    id
}

async fn tell(app: &mut App, query: Query) {
    settle(app, Message::SavedQueries(query)).await;
}

/// Saves the tab in view under a name that is free.
async fn save_as(app: &mut App, name: &str) {
    tell(app, Query::SaveAs).await;
    tell(app, Query::Name(name.into())).await;
    tell(app, Query::SaveName).await;
}

fn saved(queries: &MemoryQueries) -> Vec<SavedQuery> {
    queries.saved.lock().unwrap().clone()
}

/// The names and texts that are saved.
fn texts(queries: &MemoryQueries) -> Vec<(String, String)> {
    let all = saved(queries).into_iter();
    all.map(|query| (query.name, query.sql)).collect()
}

fn pairs(expect: &[(&str, &str)]) -> Vec<(String, String)> {
    let pair = |(name, sql): &(&str, &str)| (name.to_string(), sql.to_string());
    expect.iter().map(pair).collect()
}

/// As another window of Datadam would.
fn change_elsewhere(queries: &MemoryQueries, change: QueryChange) {
    let mut saved = queries.saved.lock().unwrap();
    datadam_core::usecase::saved_queries::apply(&mut saved, change).unwrap();
}

/// The title and text of the last notification.
fn notice(app: &App) -> String {
    let toast = app.toasts.last().unwrap();
    format!("{}: {}", toast.title, toast.body)
}

fn press(letter: &str, modifiers: Modifiers) -> Event {
    Event::Keyboard(keyboard::Event::KeyPressed {
        key: Key::Character(letter.into()),
        modified_key: Key::Character(letter.into()),
        physical_key: key::Physical::Unidentified(key::NativeCode::Unidentified),
        location: keyboard::Location::Standard,
        modifiers,
        // As macOS gives it, also with Cmd.
        text: Some(letter.into()),
        repeat: false,
    })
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
        dialect: Dialect::MySql,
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

// ---------------------------------------------------------------------------
// Saving
// ---------------------------------------------------------------------------

#[tokio::test]
async fn the_first_time_it_asks_for_a_name() {
    let (mut app, conn, queries) = app_on(DriverKind::MariaDb);
    let id = open(&mut app, conn, Some("shop"), "SELECT 1;\nSELECT 2");
    tell(&mut app, Query::Save).await;
    assert!(app.queries.naming.is_some() && saved(&queries).is_empty());

    let mut window = Window::new(app, SIZE);
    for text in ["Save query", "Name", "For", "Shop · shop", "Save", "Cancel"] {
        assert!(window.shows(text), "{text}");
    }
    window
        .update(Message::SavedQueries(Query::Name(" Orders ".into())))
        .await;
    window.key(Named::Enter);
    let tasks = std::mem::take(&mut window.tasks);
    let app = &mut window.app;
    settle_task(app, Task::batch(tasks)).await;

    assert!(app.queries.naming.is_none());
    let query = &saved(&queries)[0];
    // The whole text of the tab.
    assert_eq!(
        (&*query.name, &*query.sql),
        ("Orders", "SELECT 1;\nSELECT 2")
    );
    assert_eq!((query.conn, &*query.conn_name), (conn, "Shop"));
    assert_eq!(query.driver, DriverKind::MariaDb);
    assert_eq!(query.database.as_deref(), Some("shop"));
    assert_eq!(tab(app, id).title, "Orders");
    assert!(sql(app, id).saved.is_some() && !sql(app, id).has_unsaved_query());
    assert_eq!(notice(app), "Query saved: Orders");
}

#[tokio::test]
async fn after_that_it_saves_the_same_query_and_its_database() {
    let (mut app, conn, queries) = app_on(DriverKind::MariaDb);
    let id = open(&mut app, conn, Some("shop"), "SELECT 1");
    save_as(&mut app, "Orders").await;
    let first = saved(&queries)[0].id;

    type_sql(&mut app, id, "SELECT 2");
    let _ = app.update(Message::SetDatabase(id, DbChoice(Some("stock".into()))));
    tell(&mut app, Query::Save).await;
    assert!(app.queries.naming.is_none());
    assert_eq!(texts(&queries), pairs(&[("Orders", "SELECT 2")]));
    let query = &saved(&queries)[0];
    assert_eq!(
        (query.id, query.database.as_deref()),
        (first, Some("stock"))
    );
    assert!(!sql(&app, id).has_unsaved_query());
}

#[tokio::test]
async fn save_as_makes_a_second_query_that_the_tab_then_has() {
    let (mut app, conn, queries) = app_on(DriverKind::MariaDb);
    let id = open(&mut app, conn, None, "SELECT 1");
    save_as(&mut app, "Orders").await;
    type_sql(&mut app, id, "SELECT 2");
    tell(&mut app, Query::SaveAs).await;
    // To change a bit of it.
    assert_eq!(app.queries.naming.as_ref().unwrap().name, "Orders");
    tell(&mut app, Query::Name("Orders of today".into())).await;
    tell(&mut app, Query::SaveName).await;
    let both = [("Orders", "SELECT 1"), ("Orders of today", "SELECT 2")];
    assert_eq!(texts(&queries), pairs(&both));

    assert_eq!(tab(&app, id).title, "Orders of today");
    type_sql(&mut app, id, "SELECT 3");
    tell(&mut app, Query::Save).await;
    let both = [("Orders", "SELECT 1"), ("Orders of today", "SELECT 3")];
    assert_eq!(texts(&queries), pairs(&both));
}

#[tokio::test]
async fn a_name_has_1_to_100_characters() {
    let (mut app, conn, queries) = app_on(DriverKind::MariaDb);
    open(&mut app, conn, None, "SELECT 1");
    tell(&mut app, Query::Save).await;
    for bad in ["", "  ", &"é".repeat(101)] {
        tell(&mut app, Query::Name(bad.into())).await;
        tell(&mut app, Query::SaveName).await;
        assert!(app.queries.naming.is_some());
    }
    let window = Window::new(app, SIZE);
    assert!(window.shows("A name has at most 100 characters."));
    assert!(saved(&queries).is_empty());
}

#[tokio::test]
async fn a_name_that_is_taken_asks_whether_to_replace_that_query() {
    let (mut app, conn, queries) = app_on(DriverKind::MariaDb);
    open(&mut app, conn, None, "SELECT 1");
    save_as(&mut app, "Orders").await;
    let second = open(&mut app, conn, None, "SELECT 2");
    save_as(&mut app, "ORDERS").await;
    assert_eq!(texts(&queries), pairs(&[("Orders", "SELECT 1")]));
    let mut window = Window::new(app, SIZE);
    assert!(window.shows("Replace the saved query?"));
    assert!(window.shows("Shop already has a saved query \"ORDERS\"."));

    // Enter by habit does not replace it: it goes back to the name.
    window.key(Named::Enter);
    assert!(window.app.queries.naming.as_ref().unwrap().taken.is_none());
    assert!(window.shows("Save query"));
    let mut app = window.app;
    assert_eq!(app.queries.naming.as_ref().unwrap().name, "ORDERS");

    tell(&mut app, Query::SaveName).await;
    tell(&mut app, Query::ReplaceName).await;
    assert!(app.queries.naming.is_none());
    assert_eq!(texts(&queries), pairs(&[("ORDERS", "SELECT 2")]));
    assert_eq!(tab(&app, second).title, "ORDERS");

    // On another connection the name is free.
    let other = add_connection(&mut app, "Test", DriverKind::MariaDb);
    open(&mut app, other, None, "SELECT 3");
    save_as(&mut app, "orders").await;
    assert_eq!(saved(&queries).len(), 2);
}

#[tokio::test]
async fn the_database_can_come_from_a_typed_use() {
    let (mut app, conn, queries) = app_on(DriverKind::MariaDb);
    let mut config = app.config.get(conn).unwrap().clone();
    config.database = Some("shop".into());
    app.config.upsert(config);
    let id = open(&mut app, conn, None, "SELECT 1");
    let _ = app.update(Message::SetDatabase(id, DbChoice(None)));

    for (session, database, shown) in [
        (SessionDatabase::FromSettings, None, "Shop · no database"),
        // The default of the connection: the query opens without one.
        (
            SessionDatabase::In(Some("shop".into())),
            None,
            "Shop · no database",
        ),
        (SessionDatabase::Unknown, None, "Shop · no database"),
        (
            SessionDatabase::In(Some("stock".into())),
            Some("stock"),
            "Shop · stock",
        ),
    ] {
        ran(&mut app, id, session.clone());
        tell(&mut app, Query::SaveAs).await;
        let mut window = Window::new(app, SIZE);
        assert!(window.visible(shown).is_some(), "{session:?}");
        app = window.app;
        tell(&mut app, Query::Name(format!("{session:?}"))).await;
        tell(&mut app, Query::SaveName).await;
        let query = saved(&queries).pop().unwrap();
        assert_eq!(query.database.as_deref(), database, "{session:?}");
        assert!(!sql(&app, id).has_unsaved_query(), "{session:?}");
    }
}

#[tokio::test]
async fn only_sql_that_reads_is_saved() {
    for (driver, statement) in [
        (DriverKind::MariaDb, "UPDATE orders SET paid = 1"),
        (DriverKind::MySql, "SELECT 1 INTO OUTFILE '/tmp/x'"),
        (DriverKind::MySql, "SET a = 1"),
        (DriverKind::Postgres, "SELECT nextval('ids')"),
        (DriverKind::Postgres, "DELETE FROM orders"),
    ] {
        let (mut app, conn, queries) = app_on(driver);
        let text = format!("SELECT 1; {statement}; SELECT 2");
        let id = open(&mut app, conn, None, &text);
        save_as(&mut app, "Orders").await;
        let refused = app.queries.naming.as_ref().unwrap().refused.clone();
        assert!(refused.unwrap().ends_with(&format!(": {statement}")));
        assert!(saved(&queries).is_empty(), "{statement}");

        // Also when the query was there already.
        tell(&mut app, Query::CancelName).await;
        type_sql(&mut app, id, "SHOW search_path");
        save_as(&mut app, "Orders").await;
        type_sql(&mut app, id, &text);
        tell(&mut app, Query::Save).await;
        assert!(notice(&app).starts_with("Query not saved: "));
        assert!(notice(&app).ends_with(statement), "{}", notice(&app));
        assert_eq!(texts(&queries), pairs(&[("Orders", "SHOW search_path")]));
        assert!(sql(&app, id).has_unsaved_query());
        // No SQL goes to the log.
        assert_eq!(logged(&app, statement), 0);
        assert_eq!(logged(&app, "Orders not saved: it does more than read"), 1);
    }
}

#[tokio::test]
async fn nothing_or_too_much_is_not_saved() {
    let (mut app, conn, queries) = app_on(DriverKind::MariaDb);
    let long = format!("SELECT '{}'", "x".repeat(1024 * 1024));
    for (text, why) in [
        (" \n", "There is no statement to save."),
        (&long, "The text is larger than 1 MB."),
    ] {
        open(&mut app, conn, None, text);
        tell(&mut app, Query::Save).await;
        assert!(app.queries.naming.is_none());
        assert_eq!(notice(&app), format!("Query not saved: {why}"));
    }
    open(&mut app, conn, None, "-- only this");
    tell(&mut app, Query::Save).await;
    let refused = app.queries.naming.as_ref().unwrap().refused.clone();
    assert_eq!(refused.unwrap(), "There is no statement to save.");
    assert!(saved(&queries).is_empty());
}

#[tokio::test]
async fn a_save_that_fails_leaves_the_tab_changed() {
    let (mut app, conn, queries) = app_on(DriverKind::MariaDb);
    let id = open(&mut app, conn, None, "SELECT 1");
    let full = |on: bool| {
        *queries.error.lock().unwrap() = on.then(|| "No space left on device".into());
    };
    full(true);
    save_as(&mut app, "Orders").await;
    let problem = app.queries.naming.as_ref().unwrap().problem.clone();
    assert_eq!(problem.unwrap(), "Not saved: No space left on device");
    assert!(sql(&app, id).saved.is_none());
    full(false);
    tell(&mut app, Query::SaveName).await;
    assert!(!sql(&app, id).has_unsaved_query());

    full(true);
    type_sql(&mut app, id, "SELECT 2");
    tell(&mut app, Query::Save).await;
    assert_eq!(notice(&app), "Query not saved: No space left on device");
    assert!(sql(&app, id).has_unsaved_query());
    full(false);
    tell(&mut app, Query::Save).await;
    assert_eq!(texts(&queries), pairs(&[("Orders", "SELECT 2")]));
}

#[tokio::test]
async fn a_damaged_file_is_named() {
    let (mut app, conn, queries) = app_on(DriverKind::MariaDb);
    open(&mut app, conn, None, "SELECT 1");
    *queries.set_aside.lock().unwrap() = Some("/config/queries.json.broken".into());
    save_as(&mut app, "Orders").await;
    let told = app.toasts.iter().any(|t| {
        t.title == "Your saved queries could not be read"
            && t.body == "The old file is kept as /config/queries.json.broken"
    });
    assert!(told);
    assert_eq!(logged(&app, "/config/queries.json.broken"), 1);
}

/// A tab whose query has another text now, both here and in the file.
async fn changed_elsewhere(gone: bool) -> (App, TabId, Arc<MemoryQueries>) {
    let (mut app, conn, queries) = app_on(DriverKind::MariaDb);
    let tab = open(&mut app, conn, None, "SELECT 1");
    save_as(&mut app, "Orders").await;
    type_sql(&mut app, tab, "SELECT 'here'");
    let id = saved(&queries)[0].id;
    let change = match gone {
        true => QueryChange::Delete { id },
        false => QueryChange::Update {
            id,
            seen: None,
            sql: "SELECT 'there'".into(),
            home: None,
        },
    };
    change_elsewhere(&queries, change);
    tell(&mut app, Query::Save).await;
    assert!(app.queries.question.is_some());
    (app, tab, queries)
}

#[tokio::test]
async fn a_query_that_was_changed_elsewhere_is_not_just_replaced() {
    let there = pairs(&[("Orders", "SELECT 'there'")]);
    let (app, tab, queries) = changed_elsewhere(false).await;
    assert_eq!(texts(&queries), there);
    let mut window = Window::new(app, SIZE);
    for text in ["\"Orders\"", "Replace", "Save as new…", "Cancel"] {
        assert!(window.shows(text), "{text}");
    }
    // Cancel has the focus.
    window.key(Named::Enter);
    let mut app = window.app;
    assert!(app.queries.question.is_none() && sql(&app, tab).has_unsaved_query());
    assert_eq!(texts(&queries), there);

    // It asks again.
    tell(&mut app, Query::Save).await;
    tell(&mut app, Query::Replace).await;
    assert_eq!(texts(&queries), pairs(&[("Orders", "SELECT 'here'")]));
    assert!(!sql(&app, tab).has_unsaved_query());

    let (mut app, tab, queries) = changed_elsewhere(false).await;
    tell(&mut app, Query::SaveAsNew).await;
    tell(&mut app, Query::Name("Mine".into())).await;
    tell(&mut app, Query::SaveName).await;
    let both = [("Orders", "SELECT 'there'"), ("Mine", "SELECT 'here'")];
    assert_eq!(texts(&queries), pairs(&both));
    assert!(!sql(&app, tab).has_unsaved_query());
}

#[tokio::test]
async fn a_query_that_was_deleted_elsewhere_can_be_saved_as_new() {
    let (app, tab, queries) = changed_elsewhere(true).await;
    let window = Window::new(app, SIZE);
    assert!(window.shows("The saved query was deleted"));
    assert!(window.shows("Save as new…") && !window.shows("Replace"));
    let mut app = window.app;
    tell(&mut app, Query::Replace).await;
    assert!(app.queries.question.is_some() && saved(&queries).is_empty());
    tell(&mut app, Query::SaveAsNew).await;
    tell(&mut app, Query::SaveName).await;
    assert_eq!(texts(&queries), pairs(&[("Orders", "SELECT 'here'")]));
    assert!(!sql(&app, tab).has_unsaved_query());
}

#[tokio::test]
async fn two_tabs_with_one_query_do_not_overwrite_each_other() {
    let (mut app, conn, queries) = app_on(DriverKind::MariaDb);
    let first = open(&mut app, conn, None, "SELECT 1");
    save_as(&mut app, "Orders").await;
    let query = sql(&app, first).saved.clone();
    let second = open(&mut app, conn, None, "SELECT 'second'");
    let t = app.tabs.iter_mut().find(|t| t.id == second).unwrap();
    let TabKind::Sql(s) = &mut t.kind else {
        panic!("no SQL tab");
    };
    s.saved = query;
    type_sql(&mut app, first, "SELECT 'first'");
    // Both at once: neither has an answer yet.
    let save = |app: &mut App, tab| {
        let _ = app.update(Message::Do(Action::ActivateTab(tab)));
        app.update(Message::SavedQueries(Query::Save))
    };
    let both = [save(&mut app, first), save(&mut app, second)];
    settle_task(&mut app, Task::batch(both)).await;
    assert_eq!(saved(&queries).len(), 1);
    let lost: Vec<TabId> = [first, second]
        .into_iter()
        .filter(|tab| sql(&app, *tab).has_unsaved_query())
        .collect();
    assert_eq!(lost.len(), 1);
    assert_eq!(app.queries.question.as_ref().unwrap().tab, lost[0]);
}

#[tokio::test]
async fn what_is_typed_during_a_save_still_has_to_be_saved() {
    let (mut app, conn, queries) = app_on(DriverKind::MariaDb);
    let id = open(&mut app, conn, None, "SELECT 1");
    save_as(&mut app, "Orders").await;
    type_sql(&mut app, id, "SELECT 2");
    let save = app.update(Message::SavedQueries(Query::Save));
    type_sql(&mut app, id, "SELECT 3");
    settle_task(&mut app, save).await;
    assert_eq!(texts(&queries), pairs(&[("Orders", "SELECT 2")]));
    assert!(sql(&app, id).has_unsaved_query());

    // Cmd+S again before the answer: that text is saved after it.
    type_sql(&mut app, id, "SELECT 4");
    let save = app.update(Message::SavedQueries(Query::Save));
    type_sql(&mut app, id, "SELECT 5");
    let again = app.update(Message::SavedQueries(Query::Save));
    settle_task(&mut app, Task::batch([save, again])).await;
    assert!(app.queries.question.is_none());
    assert_eq!(texts(&queries), pairs(&[("Orders", "SELECT 5")]));
    assert!(!sql(&app, id).has_unsaved_query());
}

#[tokio::test]
async fn a_late_answer_does_nothing_to_a_tab_that_closed() {
    let (mut app, conn, queries) = app_on(DriverKind::MariaDb);
    let id = open(&mut app, conn, None, "SELECT 1");
    save_as(&mut app, "Orders").await;
    for (text, fails) in [("SELECT 2", false), ("SELECT 3", true)] {
        let _ = app.update(Message::Do(Action::ActivateTab(id)));
        type_sql(&mut app, id, text);
        *queries.error.lock().unwrap() = fails.then(|| "Full".into());
        let save = app.update(Message::SavedQueries(Query::Save));
        let other = open(&mut app, conn, None, "SELECT 9");
        if fails {
            app.tabs.retain(|t| t.id != id);
        }
        settle_task(&mut app, save).await;
        assert!(sql(&app, other).saved.is_none());
        assert_eq!(tab(&app, other).title, "SQL");
        assert!(app.queries.question.is_none());
    }
    // Nobody sees the dot any more.
    assert_eq!(notice(&app), "Query not saved: Full");
    assert_eq!(texts(&queries), pairs(&[("Orders", "SELECT 2")]));
}

#[tokio::test]
async fn quitting_waits_for_a_save() {
    let (mut app, conn, queries) = app_on(DriverKind::MariaDb);
    let id = open(&mut app, conn, None, "SELECT 1");
    save_as(&mut app, "Orders").await;
    type_sql(&mut app, id, "SELECT 2");
    let save = app.update(Message::SavedQueries(Query::Save));
    assert!(!settle(&mut app, Message::Exit).await);
    assert!(settle_task(&mut app, save).await);
    assert_eq!(texts(&queries), pairs(&[("Orders", "SELECT 2")]));
}

#[tokio::test]
async fn on_another_connection_only_the_text_is_saved() {
    let (mut app, conn, queries) = app_on(DriverKind::MariaDb);
    let home = open(&mut app, conn, Some("shop"), "SELECT 1");
    save_as(&mut app, "Orders").await;
    let mut query = sql(&app, home).saved.clone().unwrap();
    query.elsewhere = true;
    let other = add_connection(&mut app, "Test", DriverKind::Postgres);
    let id = open(&mut app, other, Some("public"), "SELECT 2");
    let t = app.tabs.iter_mut().find(|t| t.id == id).unwrap();
    if let TabKind::Sql(s) = &mut t.kind {
        s.saved = Some(query);
    }
    tell(&mut app, Query::Save).await;
    let now = &saved(&queries)[0];
    assert_eq!((now.conn, &*now.sql), (conn, "SELECT 2"));
    assert_eq!(now.database.as_deref(), Some("shop"));

    // It has to read only on both kinds of server.
    for text in [
        "SELECT nextval('a')",
        "SELECT a /*! INTO OUTFILE 'x' */ FROM t",
    ] {
        type_sql(&mut app, id, text);
        tell(&mut app, Query::Save).await;
        assert!(notice(&app).ends_with(text), "{}", notice(&app));
    }
    assert_eq!(saved(&queries)[0].sql, "SELECT 2");
}

#[tokio::test]
async fn a_query_without_its_connection_gets_that_of_the_tab() {
    let (mut app, conn, queries) = app_on(DriverKind::MariaDb);
    let id = open(&mut app, conn, None, "SELECT 1");
    save_as(&mut app, "Orders").await;
    let deleted = add_connection(&mut app, "Old", DriverKind::Postgres);
    {
        let query = &mut queries.saved.lock().unwrap()[0];
        (query.conn, query.conn_deleted) = (deleted, true);
    }
    app.config.remove(deleted);
    let take = |app: &mut App, tab: TabId| {
        let t = app.tabs.iter_mut().find(|t| t.id == tab).unwrap();
        if let TabKind::Sql(s) = &mut t.kind {
            let query = s.saved.as_mut().unwrap();
            (query.conn, query.elsewhere, query.deleted) = (deleted, true, true);
        }
    };
    take(&mut app, id);
    let _ = app.update(Message::SetDatabase(id, DbChoice(Some("stock".into()))));
    tell(&mut app, Query::Save).await;
    let query = &saved(&queries)[0];
    assert_eq!((query.conn, query.conn_deleted), (conn, false));
    assert_eq!(query.database.as_deref(), Some("stock"));
    let now = sql(&app, id).saved.as_ref().unwrap();
    assert!(!now.elsewhere && !now.deleted);

    // Where its name is taken, it gets another one.
    take(&mut app, id);
    queries.saved.lock().unwrap()[0].conn = deleted;
    open(&mut app, conn, None, "SELECT 7");
    save_as(&mut app, "orders").await;
    let _ = app.update(Message::Do(Action::ActivateTab(id)));
    tell(&mut app, Query::Save).await;
    assert!(app.queries.naming.as_ref().unwrap().problem.is_some());
}

#[tokio::test]
async fn the_keys_work_in_the_editor_and_type_nothing() {
    let (mut app, conn) = app();
    let id = open(&mut app, conn, None, "SELECT 1");
    let _ = app.update(Message::PaneClicked(datadam::app::ActivePane::Editor));
    let mut window = Window::new(app, SIZE);
    let focus = iced::widget::operation::focus(datadam::ui::tabs::editor_id(id));
    window.finish(focus).await;
    let command = Modifiers::COMMAND;
    for modifiers in [command, command | Modifiers::SHIFT] {
        window.send(vec![press("s", modifiers)]);
    }
    assert_eq!(sql(&window.app, id).editor.text().trim(), "SELECT 1");
    window.send(vec![press("s", Modifiers::empty())]);
    assert_eq!(sql(&window.app, id).editor.text().trim(), "sSELECT 1");
}

#[tokio::test]
async fn escape_goes_back_and_the_editor_has_the_keyboard_again() {
    let (mut app, conn, _) = app_on(DriverKind::MariaDb);
    let id = open(&mut app, conn, None, "SELECT 1");
    let _ = app.update(Message::PaneClicked(datadam::app::ActivePane::Editor));
    let mut window = Window::new(app, SIZE);
    window.update(Message::SavedQueries(Query::Save)).await;
    window.send(vec![press("b", Modifiers::empty())]);
    assert_eq!(window.app.queries.naming.as_ref().unwrap().name, "b");
    // Another window does not open over it.
    window.update(Message::SavedQueries(Query::SaveAs)).await;
    assert_eq!(window.app.queries.naming.as_ref().unwrap().name, "b");
    window.update(Message::Escape).await;
    assert!(window.app.queries.naming.is_none());
    window.send(vec![press("c", Modifiers::empty())]);
    assert_eq!(sql(&window.app, id).editor.text().trim(), "cSELECT 1");
}

#[tokio::test]
async fn a_window_that_is_saving_stays() {
    let (mut app, conn, queries) = app_on(DriverKind::MariaDb);
    open(&mut app, conn, None, "SELECT 1");
    tell(&mut app, Query::Save).await;
    tell(&mut app, Query::Name("Orders".into())).await;
    let save = app.update(Message::SavedQueries(Query::SaveName));
    let twice = app.update(Message::SavedQueries(Query::SaveName));
    let _ = app.update(Message::Escape);
    assert!(app.queries.naming.as_ref().unwrap().is_saving());
    settle_task(&mut app, Task::batch([save, twice])).await;
    assert!(app.queries.naming.is_none());
    assert_eq!(saved(&queries).len(), 1);
}

#[test]
fn the_sql_menu_saves_the_tab_in_view() {
    let (mut app, conn) = app();
    let menu = |app: App| {
        let mut window = Window::new(app, SIZE);
        window.tell(Message::ShowMenuAt(
            datadam::app::Menu::Sql,
            iced::Point::new(70.0, 32.0),
        ));
        window
    };
    let window = menu(app);
    assert!(window.shows("Save query") && window.shows("Save query as…"));
    app = window.app;
    let _ = app.update(Message::CloseMenu);
    open(&mut app, conn, None, "SELECT 1");
    let mut window = menu(app);
    window.click("Save query as…");
    assert!(window.app.queries.naming.is_some() && window.app.menu.is_none());
}

#[tokio::test]
async fn long_names_fit_in_the_smallest_window() {
    let (mut app, conn, _) = app_on(DriverKind::MariaDb);
    let mut config = app.config.get(conn).unwrap().clone();
    config.name = "W".repeat(300);
    app.config.upsert(config);
    let long = format!("DELETE FROM {}", "w".repeat(5_000));
    open(&mut app, conn, Some(&"D".repeat(300)), &long);
    save_as(&mut app, &"N".repeat(100)).await;
    let mut window = Window::new(app, (800.0, 500.0));
    for button in ["Save", "Cancel"] {
        let seen = window.visible(button).unwrap();
        assert!(seen.x + seen.width < 800.0 && seen.y + seen.height < 500.0);
    }
    window.picture("save-long-names");
    window.app.queries.naming.as_mut().unwrap().taken = Some(1);
    assert!(window.visible("Replace").unwrap().y < 480.0);
    window.picture("save-replace");
}
