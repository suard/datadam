//! Queries that are saved under a name: saving them, finding them and opening
//! them.

use std::sync::Arc;

use datadam::app::{
    Action, ActivePane, App, ConnStatus, DbChoice, FindMessage as Find, FindStep, Menu, Message,
    SavedIn, SavedQueryMessage as Query, SqlTab, Tab, TabKind,
};
use datadam::worker::{Response, SessionDatabase, TabId};
use datadam_core::domain::{
    ConnId, ConnectionConfig, ConnectionMode, Dialect, DriverKind, QueryChange, QueryHome,
    SavedQuery,
};
use datadam_core::testing::{FakeConnector, FakeDatabase, MemoryQueries, script};
use iced::keyboard::key::Named;
use iced::keyboard::{self, Key, Modifiers, key};
use iced::widget::text_editor::{Action as Edit, Edit as Change};
use iced::{Event, Task};

use crate::window::{Window, answers, logged, retype, settle, settle_task};

const SIZE: (f32, f32) = (1280.0, 800.0);
const DOT: &str = "•";

fn app() -> (App, ConnId) {
    let (app, conn, _) = app_on(DriverKind::MariaDb);
    (app, conn)
}

/// With what it saves the queries in.
fn app_on(driver: DriverKind) -> (App, ConnId, Arc<MemoryQueries>) {
    app_to(driver, FakeConnector::to(Arc::default()))
}

fn app_to(driver: DriverKind, connector: FakeConnector) -> (App, ConnId, Arc<MemoryQueries>) {
    let queries = Arc::new(MemoryQueries::default());
    let ports = datadam_core::ports::Ports {
        queries: queries.clone(),
        connector: Arc::new(connector),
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
    // Made from the clock, two that are made at once can have the same.
    let taken = app.config.connections.iter().map(|c| c.id).max();
    let id = taken.unwrap_or_default() + 1;
    connection.id = id;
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
        driver: DriverKind::MySql,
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
    let _ = app.update(Message::PaneClicked(ActivePane::Editor));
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
    let _ = app.update(Message::PaneClicked(ActivePane::Editor));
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
        window.tell(Message::ShowMenuAt(Menu::Sql, iced::Point::new(70.0, 32.0)));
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

// ---------------------------------------------------------------------------
// Finding
// ---------------------------------------------------------------------------

/// Saves a query as another window would; the last one was opened last.
fn add_query(queries: &MemoryQueries, conn: ConnId, name: &str, database: Option<&str>) -> u64 {
    let change = QueryChange::Add {
        name: name.into(),
        home: QueryHome {
            conn,
            conn_name: "An old name".into(),
            driver: DriverKind::MariaDb,
            database: database.map(Into::into),
        },
        sql: format!("SELECT '{name}'\nFROM t"),
        replace: None,
    };
    change_elsewhere(queries, change);
    saved(queries).last().unwrap().id
}

fn find(message: Find) -> Message {
    Message::SavedQueries(Query::Finding(message))
}

/// The names in the list, from the top.
fn names(app: &App) -> Vec<String> {
    let finding = app.queries.finding.as_ref().unwrap();
    let datadam::app::Load::Ready(all) = &finding.queries else {
        panic!("no list");
    };
    let found = finding.list.found.iter();
    found.map(|at| all[*at].name.clone()).collect()
}

fn chosen(app: &App) -> &str {
    &app.queries.finding.as_ref().unwrap().chosen().unwrap().name
}

fn has_databases(app: &mut App, conn: ConnId, names: &[&str]) {
    let names = names.iter().map(|name| name.to_string()).collect();
    let _ = app.update(Message::Worker(Response::Databases(conn, Ok(names))));
}

#[tokio::test]
async fn the_window_lists_the_queries_of_all_connections() {
    let (mut app, conn, queries) = app_on(DriverKind::MariaDb);
    let closed = add_connection(&mut app, "Production", DriverKind::MariaDb);
    let mut config = app.config.get(closed).unwrap().clone();
    config.mode = ConnectionMode::ReadOnly;
    app.config.upsert(config);
    add_query(&queries, conn, "Orders", Some("shop"));
    add_query(&queries, closed, "Payments", Some("archive"));
    let gone = add_query(&queries, 77, "Gone", None);
    add_query(&queries, 78, "Unknown", None);
    change_elsewhere(
        &queries,
        QueryChange::ConnectionDeleted {
            conn: 77,
            name: "Old shop".into(),
            keep: true,
        },
    );
    change_elsewhere(&queries, QueryChange::Opened { id: gone });
    tell(&mut app, Query::Find).await;
    assert_eq!(names(&app), ["Gone", "Unknown", "Payments", "Orders"]);

    let mut window = Window::new(app, SIZE);
    for text in [
        "Orders",
        "Shop",
        "shop",
        "Payments",
        "Production",
        "🔒",
        "archive",
        "Old shop",
        "deleted",
        "An old name",
        "not found",
        "SELECT 'Gone'\nFROM t",
    ] {
        assert!(window.visible(text).is_some(), "{text}");
    }
    window.picture("find-queries");
    // It is the SQL of the chosen one.
    window.update(find(Find::Move(FindStep::Down))).await;
    assert!(window.shows("SELECT 'Unknown'\nFROM t"));
}

#[tokio::test]
async fn each_word_has_to_be_in_the_name_the_connection_or_the_database() {
    let (mut app, conn, queries) = app_on(DriverKind::MariaDb);
    add_query(&queries, conn, "Orders", Some("archive"));
    add_query(&queries, conn, "Payments", None);
    tell(&mut app, Query::Find).await;
    for (typed, found) in [
        ("PAY", &["Payments"][..]),
        // The name that the connection has now.
        ("shop", &["Payments", "Orders"]),
        ("arch ord", &["Orders"]),
        ("arch pay", &[]),
        // Not in the SQL.
        ("select", &[]),
        ("", &["Payments", "Orders"]),
    ] {
        settle(&mut app, find(Find::Typed(typed.into()))).await;
        assert_eq!(names(&app), found, "{typed}");
    }
    settle(&mut app, find(Find::Typed("nothing".into()))).await;
    // There is nothing to open.
    settle(&mut app, find(Find::Open)).await;
    let window = Window::new(app, SIZE);
    assert!(window.shows("No saved query has all of this."));
}

#[tokio::test]
async fn without_queries_it_says_how_to_save_one() {
    let (mut app, _, queries) = app_on(DriverKind::MariaDb);
    tell(&mut app, Query::Find).await;
    let window = Window::new(app, SIZE);
    let mut all = window.texts().into_iter();
    assert!(all.any(|t| t.starts_with("There are no saved queries yet. Press ")));

    let mut app = window.app;
    let _ = app.update(Message::Escape);
    *queries.error.lock().unwrap() = Some("line 3 is no JSON".into());
    tell(&mut app, Query::Find).await;
    let window = Window::new(app, SIZE);
    assert!(window.shows("The saved queries could not be read: line 3 is no JSON"));
}

fn named_key(named: Named, modifiers: Modifiers) -> Event {
    Event::Keyboard(keyboard::Event::KeyPressed {
        key: Key::Named(named),
        modified_key: Key::Named(named),
        physical_key: key::Physical::Unidentified(key::NativeCode::Unidentified),
        location: keyboard::Location::Standard,
        modifiers,
        text: None,
        repeat: false,
    })
}

/// With three queries, and the window to find them.
async fn finding() -> (Window, ConnId, Arc<MemoryQueries>) {
    let (mut app, conn, queries) = app_on(DriverKind::MariaDb);
    add_connection(&mut app, "Other", DriverKind::MariaDb);
    has_databases(&mut app, conn, &["shop"]);
    for name in ["c", "b", "a"] {
        add_query(&queries, conn, name, Some("shop"));
    }
    let mut window = Window::new(app, SIZE);
    window.update(Message::SavedQueries(Query::Find)).await;
    (window, conn, queries)
}

#[tokio::test]
async fn it_works_with_the_keyboard_alone() {
    let (mut window, conn, _) = finding().await;
    let none = Modifiers::empty();
    // The field has the focus, and keeps it.
    for (key, now) in [
        (Named::ArrowDown, "b"),
        (Named::ArrowDown, "c"),
        (Named::ArrowDown, "c"),
        (Named::ArrowUp, "b"),
        (Named::PageDown, "c"),
        (Named::PageUp, "a"),
        (Named::ArrowDown, "b"),
    ] {
        window.send(vec![named_key(key, none)]);
        assert_eq!(chosen(&window.app), now);
    }
    window.send(vec![press("c", none)]);
    assert_eq!(names(&window.app), ["c"]);
    window.send(vec![named_key(Named::Enter, none)]);
    assert!(window.app.queries.finding.is_none());
    let id = window.app.active_tab.unwrap();
    assert_eq!(
        (
            tab(&window.app, id).title.as_str(),
            tab(&window.app, id).conn
        ),
        ("c", conn)
    );
}

#[tokio::test]
async fn cmd_enter_asks_for_another_connection() {
    let (mut window, conn, _) = finding().await;
    window.send(vec![named_key(Named::Enter, Modifiers::COMMAND)]);
    assert!(window.app.tabs.is_empty());
    assert!(window.shows("Open on another connection"));
    // Its own is not in the list.
    // The navigator behind it has both.
    assert_eq!(window.visible_all("Other").len(), 2);
    assert_eq!(window.visible_all("Shop").len(), 1);
    // Escape goes back to the list, and then closes it.
    window.update(Message::Escape).await;
    assert!(window.shows("Saved queries"));

    window.click("Open on another connection…");
    let tasks = std::mem::take(&mut window.tasks);
    window.finish(Task::batch(tasks)).await;
    window.send(vec![named_key(Named::Enter, Modifiers::empty())]);
    let id = window.app.active_tab.unwrap();
    assert_ne!(tab(&window.app, id).conn, conn);
}

#[tokio::test]
async fn a_double_click_opens() {
    let (mut window, _, _) = finding().await;
    window.click("b");
    assert_eq!(chosen(&window.app), "b");
    assert!(window.app.tabs.is_empty());
    window.click("b");
    assert_eq!(tab(&window.app, window.app.active_tab.unwrap()).title, "b");
}

#[tokio::test]
async fn it_opens_in_every_pane_but_not_over_another_window() {
    let (mut app, conn, _) = app_on(DriverKind::MariaDb);
    let id = open(&mut app, conn, None, "SELECT 1");
    for pane in [ActivePane::Navigator, ActivePane::Editor, ActivePane::Grid] {
        let _ = app.update(Message::PaneClicked(pane));
        tell(&mut app, Query::Find).await;
        assert!(app.queries.finding.is_some(), "{pane:?}");
        // Nor does it save then.
        tell(&mut app, Query::SaveAs).await;
        assert!(app.queries.naming.is_none());
        let _ = app.update(Message::Escape);
        assert!(app.queries.finding.is_none());
    }
    let _ = app.update(Message::Do(Action::EditConnection(conn)));
    tell(&mut app, Query::Find).await;
    assert!(app.queries.finding.is_none());
    let _ = app.update(Message::Escape);

    // From the editor, which has the keyboard again after it.
    let _ = app.update(Message::PaneClicked(ActivePane::Editor));
    let mut window = Window::new(app, SIZE);
    window.update(Message::SavedQueries(Query::Find)).await;
    window.update(Message::Escape).await;
    window.send(vec![press("x", Modifiers::empty())]);
    assert_eq!(sql(&window.app, id).editor.text().trim(), "xSELECT 1");

    window.tell(Message::ShowMenuAt(Menu::Sql, iced::Point::new(70.0, 32.0)));
    window.click("Saved queries…");
    assert!(window.app.queries.finding.is_some());
}

#[tokio::test]
async fn the_list_is_read_each_time_and_a_late_one_is_not_used() {
    let (mut app, conn, queries) = app_on(DriverKind::MariaDb);
    let first = app.update(Message::SavedQueries(Query::Find));
    let first = answers(first);
    let _ = app.update(Message::Escape);
    add_query(&queries, conn, "New", None);
    let second = app.update(Message::SavedQueries(Query::Find));
    for answer in first {
        let _ = app.update(answer);
    }
    assert!(matches!(
        app.queries.finding.as_ref().unwrap().queries,
        datadam::app::Load::Loading
    ));
    settle_task(&mut app, second).await;
    assert_eq!(names(&app), ["New"]);
}

#[tokio::test]
async fn enter_waits_for_the_list() {
    let (mut app, conn, queries) = app_on(DriverKind::MariaDb);
    add_query(&queries, conn, "Orders", None);
    add_query(&queries, conn, "Payments", None);
    let list = app.update(Message::SavedQueries(Query::Find));
    let _ = app.update(find(Find::Typed("ord".into())));
    let _ = app.update(find(Find::Open));
    assert!(app.tabs.is_empty());
    settle_task(&mut app, list).await;
    assert_eq!(tab(&app, app.active_tab.unwrap()).title, "Orders");
}

#[tokio::test]
async fn a_query_gets_another_name_also_in_its_tabs() {
    let (mut window, conn, queries) = finding().await;
    settle(&mut window.app, find(Find::Open)).await;
    let id = window.app.active_tab.unwrap();
    let mut app = window.app;
    // Its connection does not have to be open.
    settle(&mut app, Message::Do(Action::Disconnect(conn))).await;
    tell(&mut app, Query::Find).await;
    settle(&mut app, find(Find::Rename)).await;
    settle(&mut app, find(Find::RenameTo("B".into()))).await;
    settle(&mut app, find(Find::SaveRename)).await;
    let mut window = Window::new(app, SIZE);
    let taken = "Not renamed: Another saved query of this connection has this name";
    assert!(window.visible(taken).is_some());
    let mut app = window.app;
    settle(&mut app, find(Find::RenameTo(" Orders ".into()))).await;
    settle(&mut app, find(Find::SaveRename)).await;
    assert_eq!(names(&app), ["Orders", "b", "c"]);
    assert_eq!(chosen(&app), "Orders");
    assert_eq!(tab(&app, id).title, "Orders");
    assert!(!sql(&app, id).has_unsaved_query());
    assert!(matches!(app.conns[&conn].status, ConnStatus::Disconnected));

    // The tab knows that this was its own change, so a save does not ask.
    let _ = app.update(Message::Escape);
    type_sql(&mut app, id, "SELECT 2");
    tell(&mut app, Query::Save).await;
    assert!(app.queries.question.is_none());
    let query = saved(&queries).into_iter().find(|q| q.name == "Orders");
    assert_eq!(query.unwrap().sql, "SELECT 2");
}

#[tokio::test]
async fn a_rename_does_not_hide_a_change_from_elsewhere() {
    let (mut window, _, queries) = finding().await;
    settle(&mut window.app, find(Find::Open)).await;
    let mut app = window.app;
    let id = sql(&app, app.active_tab.unwrap())
        .saved
        .as_ref()
        .unwrap()
        .id;
    change_elsewhere(
        &queries,
        QueryChange::Update {
            id,
            seen: None,
            sql: "SELECT 'there'".into(),
            home: None,
        },
    );
    tell(&mut app, Query::Find).await;
    settle(&mut app, find(Find::Rename)).await;
    settle(&mut app, find(Find::RenameTo("Orders".into()))).await;
    settle(&mut app, find(Find::SaveRename)).await;
    let _ = app.update(Message::Escape);
    tell(&mut app, Query::Save).await;
    assert!(app.queries.question.is_some());
}

#[tokio::test]
async fn deleting_asks_first_and_leaves_the_text_in_the_tab() {
    let (mut window, _, queries) = finding().await;
    settle(&mut window.app, find(Find::Open)).await;
    let id = window.app.active_tab.unwrap();
    window.update(Message::SavedQueries(Query::Find)).await;
    window.click("Delete…");
    assert!(window.shows("Delete the saved query?"));
    // Enter by habit deletes nothing.
    window.key(Named::Enter);
    assert!(window.shows("Saved queries") && saved(&queries).len() == 3);
    window.update(find(Find::Delete)).await;
    window.update(find(Find::DeleteNow)).await;
    let app = &window.app;
    assert_eq!(names(app), ["b", "c"]);
    assert_eq!(tab(app, id).title, "SQL");
    assert!(sql(app, id).saved.is_none());
    assert_eq!(sql(app, id).editor.text().trim(), "SELECT 'a'\nFROM t");

    // What another window did already is no error.
    let b = saved(&queries).iter().find(|q| q.name == "b").unwrap().id;
    window.update(find(Find::Delete)).await;
    change_elsewhere(&queries, QueryChange::Delete { id: b });
    window.update(find(Find::DeleteNow)).await;
    assert_eq!(names(&window.app), ["c"]);

    *queries.error.lock().unwrap() = Some("Full".into());
    window.update(find(Find::Delete)).await;
    window.update(find(Find::DeleteNow)).await;
    assert_eq!(notice(&window.app), "Query not deleted: Full");
}

#[tokio::test]
async fn long_names_and_lists_fit_in_the_smallest_window() {
    let (mut app, conn, queries) = app_on(DriverKind::MariaDb);
    let mut config = app.config.get(conn).unwrap().clone();
    config.name = "W".repeat(300);
    app.config.upsert(config);
    for i in 0..40 {
        let name = format!("{i:02} {}", "N".repeat(90));
        add_query(&queries, conn, &name, Some(&"D".repeat(200)));
    }
    let mut window = Window::new(app, (800.0, 500.0));
    window.update(Message::SavedQueries(Query::Find)).await;
    let last = "Enter: open    ";
    let fits = |window: &mut Window, what: &str| {
        let seen = window.visible_start(what).unwrap();
        let fits = seen.x + seen.width <= 740.0 && seen.y + seen.height <= 500.0;
        assert!(fits, "{what}: {seen:?}");
    };
    for what in [last, "Delete…", "Open on another connection…", "39 N"] {
        fits(&mut window, what);
    }
    window.picture("find-long-names");
    for _ in 0..39 {
        window.send(vec![named_key(Named::ArrowDown, Modifiers::empty())]);
    }
    fits(&mut window, "00 N");
    window.hover("Delete…");
    // Over the list.
    window.move_to(iced::Point::new(400.0, 200.0));
    let delta = iced::mouse::ScrollDelta::Lines { x: 0.0, y: 100.0 };
    window.send(vec![Event::Mouse(iced::mouse::Event::WheelScrolled {
        delta,
    })]);
    fits(&mut window, "39 N");
    for (message, buttons) in [
        (Find::OpenElsewhere, &["Back"][..]),
        (Find::Rename, &["Rename", "Cancel"]),
        (Find::Delete, &["Delete", "Cancel"]),
    ] {
        window.update(find(message)).await;
        for button in buttons {
            fits(&mut window, button);
        }
        window.update(Message::Escape).await;
    }
}

#[tokio::test]
async fn the_window_draws_the_same_for_any_number_of_queries() {
    let mut drawn = Vec::new();
    for count in [30, 2_000] {
        let (mut app, conn, queries) = app_on(DriverKind::MariaDb);
        let first = add_query(&queries, conn, "Orders", None);
        {
            let mut all = queries.saved.lock().unwrap();
            let query = all[0].clone();
            all.extend((1..count).map(|i| SavedQuery {
                id: first + i,
                opened: i,
                sql: "SELECT 1\n".repeat(1_000),
                ..query.clone()
            }));
        }
        tell(&mut app, Query::Find).await;
        drawn.push(Window::new(app, SIZE).texts().len());
    }
    assert_eq!(drawn[0], drawn[1]);
}

// ---------------------------------------------------------------------------
// Opening
// ---------------------------------------------------------------------------

/// Opens the query on top of the list.
async fn open_first(app: &mut App) -> TabId {
    tell(app, Query::Find).await;
    settle(app, find(Find::Open)).await;
    app.active_tab.unwrap()
}

/// Opens the query on top of the list on the only other connection, or the one
/// with this name.
async fn open_first_on(app: &mut App, name: &str) -> TabId {
    tell(app, Query::Find).await;
    settle(app, find(Find::OpenElsewhere)).await;
    settle(app, find(Find::Typed(name.into()))).await;
    settle(app, find(Find::Open)).await;
    app.active_tab.unwrap()
}

#[tokio::test]
async fn opening_never_runs_anything() {
    let database = Arc::new(FakeDatabase::default());
    let connector = FakeConnector::to(database.clone());
    let (mut app, conn, queries) = app_to(DriverKind::MariaDb, connector);
    has_databases(&mut app, conn, &["shop"]);
    let other = add_connection(&mut app, "Other", DriverKind::MariaDb);
    let query = add_query(&queries, conn, "Orders", Some("shop"));
    open(&mut app, conn, None, "SELECT 9");
    for _ in 0..3 {
        let id = open_first(&mut app).await;
        assert_eq!(tab(&app, id).conn, conn);
        assert_eq!(tab(&app, id).title, "Orders");
        let s = sql(&app, id);
        assert_eq!(s.database.as_deref(), Some("shop"));
        assert_eq!(s.editor.text().trim(), "SELECT 'Orders'\nFROM t");
        assert!(!s.query.running && !s.is_analysing() && !s.has_unsaved_query());
    }
    let id = open_first_on(&mut app, "Other").await;
    assert_eq!(tab(&app, id).conn, other);
    assert!(app.conns[&other].is_connected());
    assert_eq!(app.tabs.len(), 3);
    assert!(database.executed.lock().unwrap().is_empty());
    assert_eq!(*database.sessions.lock().unwrap(), 0);
    let opened = queries.changes.lock().unwrap().clone();
    assert_eq!(opened, vec![QueryChange::Opened { id: query }; 4]);
}

#[tokio::test]
async fn it_takes_the_tab_in_view_when_nothing_was_done_with_that() {
    let (mut app, conn, queries) = app_on(DriverKind::MariaDb);
    has_databases(&mut app, conn, &["shop"]);
    let other = add_connection(&mut app, "Other", DriverKind::MariaDb);
    add_query(&queries, conn, "Orders", Some("shop"));
    let empty = open(&mut app, conn, None, "");
    assert_eq!(open_first(&mut app).await, empty);
    assert_eq!(app.tabs.len(), 1);
    assert_eq!(
        sql(&app, empty).editor.text().trim(),
        "SELECT 'Orders'\nFROM t"
    );
    // Undo does not take the query away.
    let _ = app.update(Message::UndoEdit {
        tab: empty,
        redo: false,
    });
    assert!(!sql(&app, empty).has_unsaved_query());

    type Use = fn(&mut App, TabId);
    let in_use: [(&str, ConnId, Use); 5] = [
        ("another connection", other, |_, _| {}),
        ("text", conn, |app, tab| type_sql(app, tab, "SELECT 1")),
        ("text that undo brings back", conn, |app, tab| {
            type_sql(app, tab, "SELECT 1");
            type_sql(app, tab, "");
        }),
        ("a session in another database", conn, |app, tab| {
            ran(app, tab, SessionDatabase::In(Some("stock".into())));
        }),
        ("a transaction", conn, |app, tab| {
            let t = app.tabs.iter_mut().find(|t| t.id == tab).unwrap();
            if let TabKind::Sql(s) = &mut t.kind {
                s.tx.open = true;
            }
        }),
    ];
    for (why, on, used) in in_use {
        app.tabs.clear();
        let id = open(&mut app, on, None, "");
        used(&mut app, id);
        assert_ne!(open_first(&mut app).await, id, "{why}");
        assert_eq!(app.tabs.len(), 2, "{why}");
    }
}

#[tokio::test]
async fn it_goes_to_the_tab_that_has_it_on_that_connection() {
    let (mut app, conn, queries) = app_on(DriverKind::MariaDb);
    has_databases(&mut app, conn, &["shop"]);
    add_connection(&mut app, "Other", DriverKind::MariaDb);
    add_query(&queries, conn, "Orders", Some("shop"));
    let there = open_first_on(&mut app, "Other").await;
    // That one does not count.
    let here = open_first(&mut app).await;
    assert!(here != there && tab(&app, here).conn == conn);
    type_sql(&mut app, here, "SELECT 'changed'");
    open(&mut app, conn, None, "");
    assert_eq!(open_first(&mut app).await, here);
    assert_eq!(sql(&app, here).editor.text().trim(), "SELECT 'changed'");
    assert_eq!(open_first_on(&mut app, "Other").await, there);
}

#[tokio::test]
async fn a_closed_connection_is_opened_and_a_failure_keeps_the_text() {
    let (mut app, _, queries) = app_to(DriverKind::MariaDb, FakeConnector::refusing());
    let closed = add_connection(&mut app, "Closed", DriverKind::MariaDb);
    add_query(&queries, closed, "Orders", Some("shop"));
    let id = open_first(&mut app).await;
    assert!(matches!(app.conns[&closed].status, ConnStatus::Failed(_)));
    let s = sql(&app, id);
    assert_eq!(s.editor.text().trim(), "SELECT 'Orders'\nFROM t");
    assert_eq!(s.database.as_deref(), Some("shop"));
    assert!(!s.has_unsaved_query());
}

#[tokio::test]
async fn a_password_that_is_not_saved_is_asked_for_with_the_text_there() {
    let (mut app, _, queries) = app_on(DriverKind::MariaDb);
    let closed = add_connection(&mut app, "Closed", DriverKind::MariaDb);
    let mut config = app.config.get(closed).unwrap().clone();
    (config.password, config.save_password) = (String::new(), false);
    app.config.upsert(config);
    add_query(&queries, closed, "Orders", None);
    let mut window = Window::new(app, SIZE);
    window.update(Message::SavedQueries(Query::Find)).await;
    window.update(find(Find::Open)).await;
    let id = window.app.active_tab.unwrap();
    assert!(window.app.password_prompt.is_some());
    // What is typed is the password, and not SQL.
    window.send(vec![press("p", Modifiers::empty())]);
    assert_eq!(window.app.password_prompt.as_ref().unwrap().input, "p");
    assert!(!sql(&window.app, id).has_unsaved_query());
    window.update(Message::Escape).await;
    assert_eq!(tab(&window.app, id).title, "Orders");
    // Then the editor has the keyboard.
    window.send(vec![press("x", Modifiers::empty())]);
    assert!(sql(&window.app, id).has_unsaved_query());
}

#[tokio::test]
async fn quitting_asks_over_the_window_with_queries() {
    let (mut app, conn, queries) = app_on(DriverKind::MariaDb);
    add_query(&queries, conn, "Orders", None);
    let id = open_first(&mut app).await;
    type_sql(&mut app, id, "SELECT 2");
    tell(&mut app, Query::Find).await;
    assert!(!settle(&mut app, Message::CloseRequested).await);
    assert!(app.leave_question().is_some());
    let _ = app.update(Message::Escape);
    assert!(app.leave_question().is_none() && app.queries.finding.is_some());
    let _ = app.update(Message::Escape);
    assert!(app.queries.finding.is_none());
}

#[tokio::test]
async fn a_database_that_is_gone_is_named_and_not_chosen() {
    let (mut app, conn, queries) = app_on(DriverKind::MariaDb);
    has_databases(&mut app, conn, &["shop"]);
    add_query(&queries, conn, "Orders", Some("stock"));
    tell(&mut app, Query::Find).await;
    let _ = app.update(find(Find::Open));
    let id = app.active_tab.unwrap();
    // The list can be old, so it is read again first.
    assert_eq!(sql(&app, id).database.as_deref(), Some("stock"));
    has_databases(&mut app, conn, &["shop", "stock"]);
    assert_eq!(sql(&app, id).database.as_deref(), Some("stock"));
    // Later it is the user who knows.
    has_databases(&mut app, conn, &["shop"]);
    assert_eq!(sql(&app, id).database.as_deref(), Some("stock"));

    app.tabs.clear();
    has_databases(&mut app, conn, &["shop"]);
    tell(&mut app, Query::Find).await;
    let _ = app.update(find(Find::Open));
    let id = app.active_tab.unwrap();
    has_databases(&mut app, conn, &["shop"]);
    assert_eq!(sql(&app, id).database, None);
    assert_eq!(
        notice(&app),
        "The database is not there: Shop has no database stock any more. \
         None is chosen in the tab."
    );
    // That is no change, and a save leaves the database of the query.
    assert!(!sql(&app, id).has_unsaved_query());
    type_sql(&mut app, id, "SELECT 2");
    tell(&mut app, Query::Save).await;
    assert_eq!(saved(&queries)[0].database.as_deref(), Some("stock"));
}

#[tokio::test]
async fn a_database_stays_chosen_when_the_list_does_not_come() {
    let (mut app, _, queries) = app_on(DriverKind::MariaDb);
    let closed = add_connection(&mut app, "Closed", DriverKind::MariaDb);
    add_query(&queries, closed, "Orders", Some("stock"));
    tell(&mut app, Query::Find).await;
    let _ = app.update(find(Find::Open));
    let id = app.active_tab.unwrap();
    let info = FakeDatabase::default();
    let info = datadam_core::ports::Database::server_info(&info).clone();
    let _ = app.update(Message::Worker(Response::Connected(closed, Ok(info))));
    let failed = Response::Databases(closed, Err("No privilege".into()));
    let _ = app.update(Message::Worker(failed));
    assert_eq!(sql(&app, id).database.as_deref(), Some("stock"));
}

#[tokio::test]
async fn without_a_database_it_opens_without_one() {
    let (mut app, conn, queries) = app_on(DriverKind::MariaDb);
    let mut config = app.config.get(conn).unwrap().clone();
    config.database = Some("shop".into());
    app.config.upsert(config);
    add_query(&queries, conn, "Orders", None);
    let id = open_first(&mut app).await;
    assert_eq!(sql(&app, id).database, None);
    assert!(!sql(&app, id).has_unsaved_query());
}

#[tokio::test]
async fn on_another_connection_it_keeps_its_own() {
    let (mut app, conn, queries) = app_on(DriverKind::MariaDb);
    let other = add_connection(&mut app, "Warehouse", DriverKind::Postgres);
    add_connection(&mut app, "Third", DriverKind::MySql);
    add_query(&queries, conn, "Orders", Some("shop"));
    let before = app.toasts.len();
    let id = open_first_on(&mut app, "ware").await;
    assert_eq!(tab(&app, id).conn, other);
    // There a name of MySQL says nothing.
    assert_eq!(sql(&app, id).database, None);
    let told = app.toasts[before..].iter().any(|t| {
        t.title == "Made for another kind of server"
            && t.body == "Orders was saved for MariaDB. Its SQL may not work on PostgreSQL."
    });
    assert!(told);
    type_sql(&mut app, id, "SELECT 2");
    tell(&mut app, Query::Save).await;
    let query = &saved(&queries)[0];
    assert_eq!((query.conn, &*query.sql), (conn, "SELECT 2"));
    assert_eq!(query.database.as_deref(), Some("shop"));

    // MySQL and MariaDB are of one kind.
    let before = app.toasts.len();
    let id = open_first_on(&mut app, "third").await;
    assert_eq!(sql(&app, id).saved.as_ref().unwrap().conn, conn);
    let titles = app.toasts[before..].iter().map(|t| t.title.as_str());
    assert!(!titles.into_iter().any(|t| t.starts_with("Made for")));
}

#[tokio::test]
async fn another_kind_of_server_has_the_default_of_its_connection() {
    let (mut app, conn, queries) = app_on(DriverKind::Postgres);
    let other = add_connection(&mut app, "Other", DriverKind::MySql);
    let mut config = app.config.get(other).unwrap().clone();
    config.database = Some("stock".into());
    app.config.upsert(config);
    add_query(&queries, conn, "Orders", Some("public"));
    queries.saved.lock().unwrap()[0].driver = DriverKind::Postgres;
    // Its server lists no databases, but that is not about the query.
    let id = open_first_on(&mut app, "other").await;
    assert_eq!(sql(&app, id).database.as_deref(), Some("stock"));
    assert!(!sql(&app, id).has_unsaved_query());
}

#[tokio::test]
async fn without_its_connection_it_asks_for_another_one() {
    let (mut app, conn, queries) = app_on(DriverKind::MariaDb);
    let deleted = add_query(&queries, 77, "Deleted", None);
    let unknown = add_query(&queries, 78, "Unknown", None);
    change_elsewhere(
        &queries,
        QueryChange::ConnectionDeleted {
            conn: 77,
            name: "Old".into(),
            keep: true,
        },
    );
    for (id, name, then) in [(deleted, "Deleted", conn), (unknown, "Unknown", 78)] {
        tell(&mut app, Query::Find).await;
        settle(&mut app, find(Find::Typed(name.into()))).await;
        settle(&mut app, find(Find::Open)).await;
        assert!(app.queries.finding.is_some(), "{name}");
        let window = Window::new(app, SIZE);
        assert!(window.shows("Open on another connection") && window.shows("Shop"));
        app = window.app;
        settle(&mut app, find(Find::Open)).await;
        let tab_id = app.active_tab.unwrap();
        assert_eq!(tab(&app, tab_id).conn, conn);
        type_sql(&mut app, tab_id, "SELECT 2");
        tell(&mut app, Query::Save).await;
        let all = saved(&queries);
        let query = all.iter().find(|q| q.id == id).unwrap();
        assert_eq!((query.conn, query.conn_deleted), (then, false), "{name}");
        assert_eq!(query.sql, "SELECT 2");
    }
}

// ---------------------------------------------------------------------------

/// A key with its place on the keyboard: pressed, or still held down.
fn key_at(mut event: Event, place: key::Code, held: bool) -> Event {
    if let Event::Keyboard(keyboard::Event::KeyPressed {
        physical_key,
        repeat,
        ..
    }) = &mut event
    {
        (*physical_key, *repeat) = (key::Physical::Code(place), held);
    }
    event
}

/// Sends a key, and does everything that follows.
async fn send_key(window: &mut Window, event: Event) {
    window.tasks.clear();
    window.send(vec![event]);
    let tasks = std::mem::take(&mut window.tasks);
    window.finish(Task::batch(tasks)).await;
}

fn enter(held: bool) -> Event {
    let event = named_key(Named::Enter, Modifiers::empty());
    key_at(event, key::Code::Enter, held)
}

fn lines(window: &Window, id: TabId) -> usize {
    sql(&window.app, id).editor.line_count()
}

#[tokio::test]
async fn enter_that_is_held_does_not_go_on_in_the_editor() {
    // It opens a query.
    let (mut window, ..) = finding().await;
    send_key(&mut window, enter(false)).await;
    assert!(window.app.queries.finding.is_none());
    let id = window.app.active_tab.unwrap();
    let before = lines(&window, id);
    for _ in 0..3 {
        send_key(&mut window, enter(true)).await;
    }
    assert_eq!(lines(&window, id), before);
    assert!(!sql(&window.app, id).has_unsaved_query());
    // Pressed again it is for the editor, for as long as it is held.
    for held in [false, true, true] {
        send_key(&mut window, enter(held)).await;
    }
    assert_eq!(lines(&window, id), before + 3);

    // It saves a name.
    window.update(Message::SavedQueries(Query::SaveAs)).await;
    let name = Query::Name("New".into());
    window.update(Message::SavedQueries(name)).await;
    send_key(&mut window, enter(false)).await;
    assert!(window.app.queries.naming.is_none());
    send_key(&mut window, enter(true)).await;
    assert_eq!(lines(&window, id), before + 3);
    assert!(!sql(&window.app, id).has_unsaved_query());
}

#[tokio::test]
async fn a_shortcut_that_is_held_types_nothing_when_cmd_is_let_go_first() {
    let (mut window, ..) = finding().await;
    send_key(&mut window, enter(false)).await;
    let id = window.app.active_tab.unwrap();
    let letter = |letter, modifiers, held| {
        let place = match letter {
            "s" => key::Code::KeyS,
            _ => key::Code::KeyO,
        };
        key_at(press(letter, modifiers), place, held)
    };
    let (none, command) = (Modifiers::empty(), Modifiers::COMMAND);

    // In the editor.
    send_key(&mut window, letter("s", command, false)).await;
    for modifiers in [command, none, none] {
        send_key(&mut window, letter("s", modifiers, true)).await;
    }
    assert!(!sql(&window.app, id).has_unsaved_query());

    // In the field of the window that it opens.
    send_key(&mut window, letter("o", command, false)).await;
    window.update(Message::SavedQueries(Query::Find)).await;
    for modifiers in [command, none, none] {
        send_key(&mut window, letter("o", modifiers, true)).await;
    }
    let typed = |window: &Window| {
        window
            .app
            .queries
            .finding
            .as_ref()
            .unwrap()
            .list
            .typed
            .clone()
    };
    assert_eq!(typed(&window), "");
    // Pressed again it is a letter, also while it is held.
    for held in [false, true] {
        send_key(&mut window, letter("o", none, held)).await;
    }
    assert_eq!(typed(&window), "oo");
}

#[tokio::test]
async fn what_is_chosen_while_the_list_is_read_again_stays_chosen() {
    let (window, ..) = finding().await;
    let mut app = window.app;
    settle(&mut app, find(Find::Rename)).await;
    settle(&mut app, find(Find::RenameTo("a2".into()))).await;
    // The answer to the rename is there, and that with the list not yet.
    let save = app.update(find(Find::SaveRename));
    let lists: Vec<_> = answers(save).into_iter().map(|m| app.update(m)).collect();
    assert_eq!(chosen(&app), "a");
    settle(&mut app, find(Find::Move(FindStep::Down))).await;
    assert_eq!(chosen(&app), "b");
    settle_task(&mut app, Task::batch(lists)).await;
    assert_eq!(names(&app), ["a2", "b", "c"]);
    assert_eq!(chosen(&app), "b");
}

/// The same connection is for this kind of server now.
fn becomes(app: &mut App, conn: ConnId, driver: DriverKind) {
    let mut config = app.config.get(conn).unwrap().clone();
    config.driver = driver;
    app.config.upsert(config);
}

#[tokio::test]
async fn a_save_keeps_the_kind_of_server_that_its_connection_is_now() {
    let (mut app, conn, queries) = app_on(DriverKind::MariaDb);
    add_query(&queries, conn, "Orders", Some("shop"));
    becomes(&mut app, conn, DriverKind::Postgres);
    let another = |app: &App| {
        let title = "Made for another kind of server";
        app.toasts.iter().filter(|t| t.title == title).count()
    };
    let id = open_first(&mut app).await;
    assert_eq!(another(&app), 1);

    // It has to read only there, and not where it was.
    type_sql(&mut app, id, "SELECT nextval('a')");
    tell(&mut app, Query::Save).await;
    assert!(notice(&app).ends_with("SELECT nextval('a')"));
    let only_here = "SELECT a /*! INTO OUTFILE 'x' */ FROM t";
    type_sql(&mut app, id, only_here);
    tell(&mut app, Query::Save).await;
    let query = &saved(&queries)[0];
    assert_eq!((&*query.sql, query.conn), (only_here, conn));
    assert_eq!(
        (query.driver, &query.database),
        (DriverKind::Postgres, &None)
    );
    assert!(!sql(&app, id).has_unsaved_query());

    app.toasts.clear();
    settle(&mut app, Message::Do(Action::CloseTab(id))).await;
    open_first(&mut app).await;
    assert_eq!(another(&app), 0);
}

#[tokio::test]
async fn another_server_that_speaks_the_same_sql_leaves_the_database() {
    let (mut app, conn, queries) = app_on(DriverKind::MariaDb);
    has_databases(&mut app, conn, &["stock"]);
    add_query(&queries, conn, "Orders", Some("shop"));
    becomes(&mut app, conn, DriverKind::MySql);
    let id = open_first(&mut app).await;
    type_sql(&mut app, id, "SELECT 2");
    tell(&mut app, Query::Save).await;
    let query = &saved(&queries)[0];
    assert_eq!((&*query.sql, query.driver), ("SELECT 2", DriverKind::MySql));
    assert_eq!(query.database.as_deref(), Some("shop"));
}
