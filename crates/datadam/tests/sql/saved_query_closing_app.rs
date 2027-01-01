//! A tab with a saved query that closes, and a connection with saved queries
//! that is deleted: what is asked, in which order, and that nothing is lost.

use std::collections::HashMap;
use std::sync::Arc;

use datadam::app::{
    Action, App, LeaveQuestion, Message, PendingDiscard, SavedQueryMessage as Query, SqlTab,
    TabKind,
};
use datadam::worker::{Response, TabId};
use datadam_core::domain::{ConnId, ConnectionConfig, Dialect, DriverKind, QueryChange};
use datadam_core::ports::Ports;
use datadam_core::testing::{MemoryQueries, script};
use iced::Task;
use iced::keyboard::key::Named;

use crate::window::{
    Window, answers, app_with, changed_query, connected, retype, run_sql, settle, settle_task,
};

const SIZE: (f32, f32) = (1280.0, 800.0);

struct Setup {
    app: App,
    conn: ConnId,
    queries: Arc<MemoryQueries>,
}

fn setup() -> Setup {
    let queries = Arc::new(MemoryQueries::default());
    let mut app = app_with(Ports {
        queries: queries.clone(),
        ..datadam_core::testing::ports()
    });
    app.motion.enabled = false;
    let conn = connected(&mut app, DriverKind::MariaDb);
    Setup { app, conn, queries }
}

impl Setup {
    /// Says whether Datadam quit.
    async fn send(&mut self, message: Message) -> bool {
        settle(&mut self.app, message).await
    }

    async fn answer(&mut self, answer: Query) -> bool {
        self.send(Message::SavedQueries(answer)).await
    }

    async fn close(&mut self, tab: TabId) {
        self.send(Message::Do(Action::CloseTab(tab))).await;
    }

    async fn delete(&mut self) {
        let delete = Action::DeleteConnection(self.conn);
        self.send(Message::Do(delete)).await;
    }

    fn type_sql(&mut self, tab: TabId, text: &str) {
        for action in retype(text) {
            let _ = self.app.update(Message::Editor(tab, action));
        }
    }

    async fn open(&mut self, conn: ConnId, sql: &str) -> TabId {
        self.send(Message::Do(Action::OpenSql {
            conn,
            database: None,
            sql: sql.into(),
        }))
        .await;
        self.app.active_tab.unwrap()
    }

    async fn changed_on(&mut self, conn: ConnId, name: &str, text: &str) -> TabId {
        changed_query(&mut self.app, conn, name, text).await
    }

    async fn changed(&mut self, name: &str, text: &str) -> TabId {
        self.changed_on(self.conn, name, text).await
    }

    fn add_connection(&mut self, name: &str) -> ConnId {
        let mut connection = ConnectionConfig::new(DriverKind::MariaDb);
        connection.name = name.into();
        connection.password = "secret".into();
        let id = connection.id;
        self.app.config.upsert(connection);
        id
    }

    fn sql(&self, tab: TabId) -> &SqlTab {
        match &self.app.tab(tab).expect("the tab is there").kind {
            TabKind::Sql(s) => s,
            _ => panic!("no SQL tab"),
        }
    }

    fn is_open(&self, tab: TabId) -> bool {
        self.app.tab(tab).is_some()
    }

    fn asks_to_save(&self, what: PendingDiscard) -> bool {
        matches!(self.app.leave_question(),
            Some(LeaveQuestion::Unsaved { what: asked, .. }) if *asked == what)
    }

    /// Nothing is asked any more.
    fn is_quiet(&self) -> bool {
        !self.app.modal_open()
    }

    /// What is saved: the text of each name.
    fn saved(&self) -> HashMap<String, String> {
        let saved = self.queries.saved.lock().unwrap();
        let pair = |q: &datadam_core::domain::SavedQuery| (q.name.clone(), q.sql.clone());
        saved.iter().map(pair).collect()
    }

    fn text(&self, name: &str) -> String {
        self.saved()[name].clone()
    }

    /// As another window of Datadam would.
    fn change_elsewhere(&self, change: QueryChange) {
        let mut saved = self.queries.saved.lock().unwrap();
        datadam_core::usecase::saved_queries::apply(&mut saved, change).unwrap();
    }

    fn id(&self, name: &str) -> u64 {
        let saved = self.queries.saved.lock().unwrap();
        saved.iter().find(|q| q.name == name).unwrap().id
    }

    fn fail(&self, error: Option<&str>) {
        *self.queries.error.lock().unwrap() = error.map(Into::into);
    }

    fn notices(&self) -> Vec<&str> {
        self.app.toasts.iter().map(|t| &*t.title).collect()
    }

    fn open_transaction(&mut self, tab: TabId) {
        let _ = self.app.update(Message::ToggleCommitMode(tab));
        let _ = run_sql(&mut self.app, tab, true);
        let _ = self.app.update(Message::Worker(Response::QueryDone {
            tab,
            sql: script(Dialect::MySql, "UPDATE t SET a = 1"),
            result: Ok(vec![].into()),
            lost_session: false,
            in_transaction: Some(true),
            session_database: None,
        }));
        assert!(self.sql(tab).tx.open);
    }
}

// ---------------------------------------------------------------------------
// A tab
// ---------------------------------------------------------------------------

#[tokio::test]
async fn closing_a_changed_tab_asks_first() {
    let mut s = setup();
    let tab = s.changed("Orders", "SELECT 2").await;
    s.close(tab).await;
    assert!(s.is_open(tab) && s.asks_to_save(PendingDiscard::CloseTab(tab)));
    let window = Window::new(s.app, SIZE);
    for text in [
        "Save the changes to \"Orders\"?",
        "Save",
        "Save as new…",
        "Don't save",
        "Cancel",
    ] {
        assert!(window.shows(text), "{text}");
    }
}

#[tokio::test]
async fn cancel_and_escape_leave_the_tab_as_it_is() {
    for cancel in [Message::SavedQueries(Query::CancelLeaving), Message::Escape] {
        let mut s = setup();
        let tab = s.changed("Orders", "SELECT 2").await;
        s.close(tab).await;
        s.send(cancel).await;
        assert!(s.is_open(tab) && s.is_quiet());
        assert!(s.sql(tab).has_unsaved_query());
        assert_eq!(s.text("Orders"), "SELECT 1");
    }
}

#[tokio::test]
async fn enter_by_habit_changes_nothing() {
    let mut s = setup();
    let tab = s.changed("Orders", "SELECT 2").await;
    s.close(tab).await;
    let mut window = Window::new(s.app, SIZE);
    window.key(Named::Enter);
    assert!(window.app.leave_question().is_none());
    assert!(window.app.tab(tab).is_some());
}

#[tokio::test]
async fn save_closes_the_tab_when_it_is_saved() {
    let mut s = setup();
    let tab = s.changed("Orders", "SELECT 2").await;
    s.close(tab).await;
    let save = s.app.update(Message::SavedQueries(Query::SaveAndClose));
    assert!(s.is_open(tab), "not before the answer");
    settle_task(&mut s.app, save).await;
    assert!(!s.is_open(tab) && s.is_quiet());
    assert_eq!(s.text("Orders"), "SELECT 2");
}

#[tokio::test]
async fn dont_save_closes_it_and_leaves_what_is_saved() {
    let mut s = setup();
    let tab = s.changed("Orders", "SELECT 2").await;
    s.close(tab).await;
    s.answer(Query::DontSave).await;
    assert!(!s.is_open(tab) && s.is_quiet());
    assert_eq!(s.text("Orders"), "SELECT 1");
}

#[tokio::test]
async fn save_as_new_asks_for_the_name_and_then_closes() {
    let mut s = setup();
    let tab = s.changed("Orders", "SELECT 2").await;
    // Who does not give a name keeps the tab.
    s.close(tab).await;
    s.answer(Query::SaveNewAndClose).await;
    assert!(s.app.queries.naming.is_some());
    s.answer(Query::CancelName).await;
    assert!(s.is_open(tab) && s.is_quiet());

    s.close(tab).await;
    s.answer(Query::SaveNewAndClose).await;
    s.answer(Query::Name("New orders".into())).await;
    s.answer(Query::SaveName).await;
    assert!(!s.is_open(tab) && s.is_quiet());
    assert_eq!(s.text("Orders"), "SELECT 1");
    assert_eq!(s.text("New orders"), "SELECT 2");
}

#[tokio::test]
async fn without_a_change_or_a_saved_query_nothing_is_asked() {
    let mut s = setup();
    let same = s.changed("Orders", "SELECT 1").await;
    s.close(same).await;
    assert!(!s.is_open(same));
    let ordinary = s.open(s.conn, "SELECT 1").await;
    s.type_sql(ordinary, "SELECT 2");
    s.close(ordinary).await;
    assert!(!s.is_open(ordinary) && s.is_quiet());
}

#[tokio::test]
async fn sql_that_writes_can_only_be_dropped() {
    for text in ["DELETE FROM orders", "", "-- later"] {
        let mut s = setup();
        let tab = s.changed("Orders", text).await;
        s.close(tab).await;
        for save in [Query::SaveAndClose, Query::SaveNewAndClose] {
            s.answer(save).await;
            assert!(s.is_open(tab) && s.asks_to_save(PendingDiscard::CloseTab(tab)));
        }
        let mut window = Window::new(s.app, SIZE);
        let why = match text {
            "DELETE FROM orders" => {
                "Only SQL that reads can be saved, and this does more: DELETE FROM orders"
            }
            _ => "There is no statement to save.",
        };
        assert!(window.shows(why), "{text}: {:?}", window.texts());
        window.sent.clear();
        window.click("Save");
        window.click("Save as new…");
        assert!(window.sent.is_empty(), "{:?}", window.sent);
        window.click("Don't save");
        assert!(window.app.tab(tab).is_none());
        assert_eq!(s.queries.saved.lock().unwrap()[0].sql, "SELECT 1");
    }
}

#[tokio::test]
async fn a_save_that_fails_keeps_the_tab_and_its_text() {
    let mut s = setup();
    let tab = s.changed("Orders", "SELECT 2").await;
    s.fail(Some("No space left on device"));
    s.close(tab).await;
    s.answer(Query::SaveAndClose).await;
    assert!(s.is_open(tab) && s.is_quiet());
    assert_eq!(s.sql(tab).editor.text().trim_end(), "SELECT 2");
    assert!(s.sql(tab).has_unsaved_query());
    assert_eq!(s.notices().last(), Some(&"Query not saved"));
    // Later it works.
    s.fail(None);
    s.close(tab).await;
    s.answer(Query::SaveAndClose).await;
    assert!(!s.is_open(tab));
}

#[tokio::test]
async fn a_query_that_was_changed_elsewhere_is_asked_about_before_it_closes() {
    for replace in [true, false] {
        let mut s = setup();
        let tab = s.changed("Orders", "SELECT 2").await;
        s.change_elsewhere(QueryChange::Update {
            id: s.id("Orders"),
            seen: None,
            sql: "SELECT 3".into(),
            home: None,
        });
        s.close(tab).await;
        s.answer(Query::SaveAndClose).await;
        assert!(s.is_open(tab) && s.app.queries.question.is_some());
        if replace {
            s.answer(Query::Replace).await;
            assert!(!s.is_open(tab));
            assert_eq!(s.text("Orders"), "SELECT 2");
        } else {
            s.answer(Query::CancelSave).await;
            assert!(s.is_open(tab));
            assert_eq!(s.text("Orders"), "SELECT 3");
        }
        assert!(s.is_quiet());
    }
}

#[tokio::test]
async fn what_is_typed_during_the_save_is_asked_about_again() {
    let mut s = setup();
    let tab = s.changed("Orders", "SELECT 2").await;
    s.close(tab).await;
    let save = s.app.update(Message::SavedQueries(Query::SaveAndClose));
    s.type_sql(tab, "SELECT 3");
    settle_task(&mut s.app, save).await;
    assert_eq!(s.text("Orders"), "SELECT 2");
    assert!(s.is_open(tab) && s.asks_to_save(PendingDiscard::CloseTab(tab)));
}

/// It was dropped while the save of it was under way.
#[tokio::test]
async fn a_late_answer_finds_no_tab() {
    let mut s = setup();
    let tab = s.changed("Orders", "SELECT 2").await;
    let other = s.open(s.conn, "SELECT 9").await;
    s.close(tab).await;
    let save = s.app.update(Message::SavedQueries(Query::SaveAndClose));
    s.close(tab).await;
    s.answer(Query::DontSave).await;
    assert!(!s.is_open(tab));
    settle_task(&mut s.app, save).await;
    assert!(s.is_open(other) && s.is_quiet());
    assert_eq!(s.text("Orders"), "SELECT 2");
}

#[tokio::test]
async fn the_transaction_is_asked_about_after_the_query() {
    for agrees in [true, false] {
        let mut s = setup();
        let tab = s.changed("Orders", "SELECT 2").await;
        s.open_transaction(tab);
        let what = PendingDiscard::CloseTab(tab);
        s.close(tab).await;
        assert!(s.asks_to_save(what) && s.app.confirm_discard.is_none());
        s.answer(Query::SaveAndClose).await;
        assert!(s.app.leave_question().is_none() && s.is_open(tab));
        assert_eq!(s.app.confirm_discard, Some(what));
        let answer = if agrees {
            Message::ConfirmDiscard
        } else {
            Message::CancelDiscard
        };
        s.send(answer).await;
        assert_eq!(s.is_open(tab), !agrees);
        assert!(s.is_quiet());
    }
}

#[tokio::test]
async fn disconnecting_asks_nothing_and_keeps_the_text() {
    let mut s = setup();
    let tab = s.changed("Orders", "SELECT 2").await;
    s.send(Message::Do(Action::Disconnect(s.conn))).await;
    assert!(s.is_quiet() && s.is_open(tab));
    assert!(s.sql(tab).has_unsaved_query());
}

// ---------------------------------------------------------------------------
// Quitting. Logging out and waiting for exports are in `quit_app.rs`.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn quitting_asks_once_for_all_tabs() {
    let mut s = setup();
    s.changed("Orders", "SELECT 2").await;
    s.changed("Same", "SELECT 1").await;
    s.changed("Customers", "SELECT 3").await;
    assert!(!s.send(Message::CloseRequested).await);
    assert!(s.asks_to_save(PendingDiscard::Quit));
    let window = Window::new(s.app, SIZE);
    let list = window.texts();
    for text in [
        "Save the changes to 2 saved queries?",
        "Orders · Shop",
        "Customers · Shop",
        "Then Datadam quits.",
        "Save all",
        "Don't save",
        "Cancel",
    ] {
        assert!(list.iter().any(|t| t == text), "{text}: {list:?}");
    }
    assert!(!window.shows("Save as new…"));
    assert!(!list.iter().any(|t| t == "Same · Shop"));
}

#[tokio::test]
async fn save_all_saves_each_and_quits() {
    let mut s = setup();
    for (name, text) in [("a", "SELECT 2"), ("b", "SELECT 3"), ("c", "SELECT 4")] {
        s.changed(name, text).await;
    }
    s.send(Message::CloseRequested).await;
    assert!(s.answer(Query::SaveAndClose).await, "it quits");
    assert_eq!(s.text("a"), "SELECT 2");
    assert_eq!(s.text("b"), "SELECT 3");
    assert_eq!(s.text("c"), "SELECT 4");
}

#[tokio::test]
async fn one_that_cannot_be_saved_stops_quitting_and_is_shown() {
    for text in ["DROP TABLE orders", ""] {
        let mut s = setup();
        s.changed("a", "SELECT 2").await;
        let bad = s.changed("b", text).await;
        s.changed("c", "SELECT 4").await;
        s.send(Message::CloseRequested).await;
        assert!(!s.answer(Query::SaveAndClose).await, "it stays");
        assert_eq!(s.app.tabs.len(), 3);
        assert_eq!(s.app.active_tab, Some(bad));
        assert_eq!(s.notices().last(), Some(&"Query not saved"));
        assert_eq!((&*s.text("a"), &*s.text("b")), ("SELECT 2", "SELECT 1"));
        assert!(s.is_quiet());
        // And it can still be dropped.
        s.send(Message::CloseRequested).await;
        assert!(s.answer(Query::DontSave).await);
    }
}

#[tokio::test]
async fn a_full_disk_stops_quitting() {
    let mut s = setup();
    let first = s.changed("a", "SELECT 2").await;
    s.changed("b", "SELECT 3").await;
    s.fail(Some("No space left on device"));
    s.send(Message::CloseRequested).await;
    assert!(!s.answer(Query::SaveAndClose).await);
    assert_eq!(s.app.active_tab, Some(first));
    assert!(s.app.tabs.iter().all(|t| s.sql(t.id).has_unsaved_query()));
    let failed = s
        .notices()
        .iter()
        .filter(|n| **n == "Query not saved")
        .count();
    assert_eq!(failed, 1, "it stopped at the first");
}

#[tokio::test]
async fn quitting_can_go_on_without_saving_or_not_at_all() {
    let mut s = setup();
    s.changed("a", "SELECT 2").await;
    s.send(Message::CloseRequested).await;
    assert!(!s.answer(Query::CancelLeaving).await);
    assert!(s.is_quiet());
    s.send(Message::CloseRequested).await;
    assert!(s.answer(Query::DontSave).await);
    assert_eq!(s.text("a"), "SELECT 1");
}

#[tokio::test]
async fn cancel_at_the_transaction_stops_quitting_too() {
    let mut s = setup();
    let tab = s.changed("a", "SELECT 2").await;
    s.open_transaction(tab);
    s.send(Message::CloseRequested).await;
    assert!(!s.answer(Query::DontSave).await);
    assert_eq!(s.app.confirm_discard, Some(PendingDiscard::Quit));
    assert!(!s.send(Message::CancelDiscard).await);
    assert!(s.is_quiet() && s.sql(tab).tx.open);
    assert!(s.sql(tab).has_unsaved_query());
    // What was agreed to then does not count any more.
    s.send(Message::CloseRequested).await;
    assert!(s.asks_to_save(PendingDiscard::Quit));
}

/// The question about the tab gives way: there is one at a time.
#[tokio::test]
async fn quitting_takes_the_place_of_another_question() {
    let mut s = setup();
    let tab = s.changed("a", "SELECT 2").await;
    s.close(tab).await;
    s.send(Message::CloseRequested).await;
    assert!(s.asks_to_save(PendingDiscard::Quit));
    s.answer(Query::CancelLeaving).await;
    assert!(s.is_quiet() && s.is_open(tab));

    let plain = s.open(s.conn, "SELECT 1").await;
    s.open_transaction(plain);
    s.close(plain).await;
    assert!(s.app.confirm_discard.is_some());
    s.send(Message::CloseRequested).await;
    assert!(s.app.confirm_discard.is_none() && s.asks_to_save(PendingDiscard::Quit));
}

/// A tab without a saved query, and a save of it under this name that is not
/// answered yet.
async fn naming(s: &mut Setup, name: &str) -> Task<Message> {
    let tab = s.open(s.conn, "SELECT 7").await;
    assert_eq!(s.app.active_tab, Some(tab));
    s.answer(Query::SaveAs).await;
    s.answer(Query::Name(name.into())).await;
    s.app.update(Message::SavedQueries(Query::SaveName))
}

#[tokio::test]
async fn a_first_save_that_fails_stops_quitting_and_says_why() {
    for full in [true, false] {
        let mut s = setup();
        s.changed("Orders", "SELECT 1").await;
        if full {
            s.fail(Some("No space left on device"));
        }
        let name = if full { "New" } else { "Orders" };
        let save = naming(&mut s, name).await;
        let tab = s.app.active_tab;
        assert!(!s.send(Message::CloseRequested).await);
        assert!(!settle_task(&mut s.app, save).await, "it stays");
        assert_eq!(s.app.active_tab, tab);
        let window = Window::new(s.app, SIZE);
        let why = if full {
            "Not saved: No space left on device"
        } else {
            "Replace the saved query?"
        };
        assert!(window.shows(why), "{:?}", window.texts());
        // And then it can quit.
        s.app = window.app;
        s.fail(None);
        let go_on = if full {
            Query::SaveName
        } else {
            Query::ReplaceName
        };
        s.answer(go_on).await;
        assert_eq!(s.text(name), "SELECT 7");
        assert!(s.send(Message::CloseRequested).await);
    }
}

/// The question about the transaction would be above the reason.
#[tokio::test]
async fn a_first_save_that_fails_takes_the_question_away() {
    let mut s = setup();
    let other = s.open(s.conn, "SELECT 1").await;
    s.open_transaction(other);
    s.app.confirm_run = None;
    s.fail(Some("No space left on device"));
    let save = naming(&mut s, "Orders").await;
    s.send(Message::CloseRequested).await;
    assert!(s.app.confirm_discard.is_some());
    settle_task(&mut s.app, save).await;
    assert!(s.app.confirm_discard.is_none());
    assert!(s.app.queries.naming.as_ref().unwrap().problem.is_some());
}

#[tokio::test]
async fn what_is_typed_while_quitting_waits_for_a_save_is_asked_about() {
    let mut s = setup();
    let tab = s.changed("Orders", "SELECT 1").await;
    let save = naming(&mut s, "New").await;
    assert!(!s.send(Message::CloseRequested).await);
    assert!(s.app.leave_question().is_none());
    s.type_sql(tab, "SELECT 2");
    assert!(!settle_task(&mut s.app, save).await);
    assert!(s.asks_to_save(PendingDiscard::Quit));
    assert!(s.answer(Query::SaveAndClose).await);
    assert_eq!(s.text("Orders"), "SELECT 2");
}

/// While the connections close there is nobody to ask any more.
#[tokio::test]
async fn nothing_can_be_typed_once_it_closes() {
    let mut s = setup();
    let tab = s.changed("Orders", "SELECT 1").await;
    let closing = s.app.update(Message::CloseRequested);
    s.type_sql(tab, "SELECT 2");
    assert!(!s.sql(tab).has_unsaved_query());
    assert!(settle_task(&mut s.app, closing).await);
}

// ---------------------------------------------------------------------------
// Deleting a connection
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_connection_without_saved_queries_is_deleted_as_before() {
    let mut s = setup();
    let other = s.add_connection("Blog");
    s.changed_on(other, "Posts", "SELECT 1").await;
    s.delete().await;
    assert!(s.app.config.get(s.conn).is_none() && s.is_quiet());
    assert_eq!(s.text("Posts"), "SELECT 1");
}

#[tokio::test]
async fn deleting_a_connection_says_how_many_queries_it_has() {
    let mut s = setup();
    let tab = s.changed("Orders", "SELECT 1").await;
    s.changed("Customers", "SELECT 1").await;
    s.delete().await;
    let keep = LeaveQuestion::Keep {
        conn: s.conn,
        count: 2,
    };
    assert_eq!(s.app.leave_question(), Some(&keep));
    assert!(s.app.config.get(s.conn).is_some() && s.is_open(tab));
    let window = Window::new(s.app, SIZE);
    for text in ["Shop has 2 saved queries.", "Keep", "Delete too", "Cancel"] {
        assert!(window.shows(text), "{text}");
    }
}

#[tokio::test]
async fn keep_is_the_default_and_leaves_the_last_name() {
    let mut s = setup();
    s.changed("Orders", "SELECT 1").await;
    s.delete().await;
    let mut window = Window::new(s.app, SIZE);
    window.key(Named::Enter);
    s.app = window.app;
    for task in window.tasks {
        settle_task(&mut s.app, task).await;
    }
    assert!(s.app.config.get(s.conn).is_none() && s.app.tabs.is_empty());
    let saved = s.queries.saved.lock().unwrap();
    assert!(saved[0].conn_deleted);
    assert_eq!((&*saved[0].conn_name, &*saved[0].sql), ("Shop", "SELECT 1"));
}

#[tokio::test]
async fn cancel_deletes_nothing() {
    let mut s = setup();
    let tab = s.changed("Orders", "SELECT 2").await;
    s.open_transaction(tab);
    let before = s.queries.saved.lock().unwrap().clone();
    for steps in 1..=3 {
        s.delete().await;
        if steps > 1 {
            s.answer(Query::KeepQueries).await;
            assert!(s.asks_to_save(PendingDiscard::Delete(s.conn)));
        }
        if steps > 2 {
            s.answer(Query::DontSave).await;
            assert!(s.app.confirm_discard.is_some());
        }
        s.send(Message::Escape).await;
        assert!(s.is_quiet(), "step {steps}");
        assert!(s.app.config.get(s.conn).is_some() && s.is_open(tab));
        assert!(s.sql(tab).has_unsaved_query() && s.sql(tab).tx.open);
        assert_eq!(*s.queries.saved.lock().unwrap(), before);
    }
}

#[tokio::test]
async fn kept_queries_can_be_saved_before_their_connection_goes() {
    let mut s = setup();
    s.changed("Orders", "SELECT 2").await;
    s.changed("Customers", "SELECT 3").await;
    s.delete().await;
    s.answer(Query::KeepQueries).await;
    let list = format!("{:?}", s.app.leave_question());
    assert!(s.asks_to_save(PendingDiscard::Delete(s.conn)), "{list}");
    s.answer(Query::SaveAndClose).await;
    assert!(s.app.config.get(s.conn).is_none() && s.is_quiet());
    assert_eq!(s.text("Orders"), "SELECT 2");
    assert_eq!(s.text("Customers"), "SELECT 3");
    let saved = s.queries.saved.lock().unwrap();
    assert!(saved.iter().all(|q| q.conn_deleted));
}

#[tokio::test]
async fn changes_of_queries_that_go_too_are_not_asked_about() {
    let mut s = setup();
    let other = s.add_connection("Blog");
    s.changed_on(other, "Posts", "SELECT 5").await;
    s.changed("Orders", "SELECT 2").await;
    s.delete().await;
    s.answer(Query::DeleteQueries).await;
    assert!(s.is_quiet() && s.app.config.get(s.conn).is_none());
    assert_eq!(s.saved().keys().collect::<Vec<_>>(), ["Posts"]);
    assert_eq!(s.app.tabs.len(), 1, "that of the other connection");
}

/// A tab on another connection stays open, and knows what became of its query.
#[tokio::test]
async fn a_tab_elsewhere_loses_its_query_or_the_connection_of_it() {
    for keep in [true, false] {
        let mut s = setup();
        let other = s.add_connection("Blog");
        let tab = s.changed("Orders", "SELECT 2").await;
        let moved = s.app.tabs.iter_mut().find(|t| t.id == tab).unwrap();
        moved.conn = other;
        if let TabKind::Sql(sql) = &mut moved.kind {
            sql.saved.as_mut().unwrap().elsewhere = true;
        }
        s.delete().await;
        let answer = if keep {
            Query::KeepQueries
        } else {
            Query::DeleteQueries
        };
        s.answer(answer).await;
        assert!(s.is_quiet() && s.app.config.get(s.conn).is_none());
        assert_eq!(s.sql(tab).editor.text().trim_end(), "SELECT 2");
        if keep {
            assert!(s.sql(tab).saved.as_ref().unwrap().deleted);
        } else {
            assert!(s.sql(tab).saved.is_none());
            assert_eq!(s.app.tab(tab).unwrap().title, "SQL");
        }
    }
}

#[tokio::test]
async fn saved_queries_that_cannot_be_read_stay_and_the_user_hears_it() {
    let mut s = setup();
    s.changed("Orders", "SELECT 1").await;
    s.fail(Some("the file is damaged"));
    s.delete().await;
    assert!(s.app.config.get(s.conn).is_none() && s.is_quiet());
    assert!(s.notices().contains(&"Saved queries not changed"));
    assert_eq!(s.text("Orders"), "SELECT 1");
}

/// Something else was opened before the list came.
#[tokio::test]
async fn a_late_list_asks_nothing_over_another_window() {
    let mut s = setup();
    s.changed("Orders", "SELECT 1").await;
    let delete = s.app.update(Message::Do(Action::DeleteConnection(s.conn)));
    let _ = s.app.update(Message::Do(Action::EditConnection(s.conn)));
    for late in answers(delete) {
        s.send(late).await;
    }
    assert!(s.app.leave_question().is_none() && s.app.config.get(s.conn).is_some());
}

#[tokio::test]
async fn quitting_waits_for_the_queries_of_a_deleted_connection() {
    let mut s = setup();
    s.changed("Orders", "SELECT 1").await;
    s.delete().await;
    let keep: Task<Message> = s.app.update(Message::SavedQueries(Query::KeepQueries));
    assert!(!s.send(Message::CloseRequested).await);
    assert!(settle_task(&mut s.app, keep).await, "then it quits");
    assert!(s.queries.saved.lock().unwrap()[0].conn_deleted);
}

// ---------------------------------------------------------------------------
// The window
// ---------------------------------------------------------------------------

#[tokio::test]
async fn long_names_and_many_tabs_fit_in_a_small_window() {
    let long = "W".repeat(100);
    let mut s = setup();
    for i in 0..12 {
        s.changed(&format!("{i}{}", &long[2..]), "SELECT 2").await;
    }
    s.send(Message::CloseRequested).await;
    let mut window = Window::new(s.app, (800.0, 500.0));
    assert!(window.shows("… and 4 more"));
    for button in ["Save all", "Don't save", "Cancel"] {
        let found = window.visible(button).expect(button);
        assert!(found.x >= 0.0 && found.x + found.width <= 800.0, "{button}");
        assert!(found.y + found.height <= 500.0, "{button}");
    }
    window.click("Cancel");
    let tab = window.app.active_tab.unwrap();
    window.tell(Message::Do(Action::CloseTab(tab)));
    for button in ["Save", "Save as new…", "Don't save", "Cancel"] {
        assert!(window.visible(button).is_some(), "{button}");
    }
}
