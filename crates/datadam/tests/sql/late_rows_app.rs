//! Answers about a table that come late: after a disconnect, after other
//! settings of the connection, or after a newer load.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use datadam::app::{
    Action, App, Clause, ClauseEdit, DataTab, FromBefore, LoadedExport, Message, TabKind,
};
use datadam::ui::connection_dialog::DialogMessage;
use datadam::ui::row_editor::{RowEditorMessage, Status};
use datadam::worker::Response;
use datadam_core::domain::export::{Block, Format};
use datadam_core::domain::{
    Cell, ColumnInfo, ConnId, ConnectionConfig, DriverKind, IndexInfo, ResultSet, RowEdit,
    TableStructure,
};
use datadam_core::error::DbError;
use datadam_core::ports::Ports;
use datadam_core::testing::{FakeConnector, FakeDatabase, column_meta, csv, with_off_ui};
use iced::Task;

use crate::window::{add_connection, answers, app_with, logged, paste, settle, settle_task};

/// A server with one row in its table, with this `id`.
fn server(id: &str) -> Arc<FakeDatabase> {
    let mut server = FakeDatabase::default();
    server.result = row(id);
    *server.structure.lock().unwrap() = TableStructure {
        columns: vec![ColumnInfo {
            name: "id".into(),
            column_type: "int".into(),
            nullable: false,
            key: "PRI".into(),
            default: None,
            extra: String::new(),
            comment: String::new(),
        }],
        indexes: vec![IndexInfo {
            name: "PRIMARY".into(),
            unique: true,
            primary: true,
            columns: vec!["id".into()],
            index_type: "BTREE".into(),
        }],
        ddl: String::new(),
    };
    Arc::new(server)
}

fn row(id: &str) -> ResultSet {
    ResultSet {
        columns: vec![column_meta("id", "INT")],
        rows: vec![vec![Cell::Text(id.into())]].into(),
        ..ResultSet::default()
    }
}

/// A table that is in view, on the old server.
struct Desk {
    app: App,
    conn: ConnId,
    tab: u64,
    old: Arc<FakeDatabase>,
    connector: Arc<FakeConnector>,
}

impl Desk {
    async fn new() -> Self {
        let old = server("old");
        let connector = Arc::new(FakeConnector::to(old.clone()));
        let mut app = app_with(Ports {
            connector: connector.clone(),
            ..datadam_core::testing::ports()
        });
        app.motion.enabled = false;
        let conn = add_connection(&mut app, DriverKind::MariaDb);
        let mut desk = Self {
            app,
            conn,
            tab: 0,
            old,
            connector,
        };
        desk.send(Message::Do(Action::OpenData {
            conn,
            database: "shop".into(),
            table: "orders".into(),
        }))
        .await;
        desk.tab = desk.app.active_tab.unwrap();
        assert_eq!((desk.shown(), desk.connects()), ("old".into(), 1));
        assert!(desk.app.can_change_rows(desk.tab));
        desk.old.executed.lock().unwrap().clear();
        desk.app.toasts.clear();
        desk
    }

    async fn send(&mut self, message: Message) {
        settle(&mut self.app, message).await;
    }

    async fn tell(&mut self, answers: Vec<Message>) {
        for answer in answers {
            self.send(answer).await;
        }
    }

    fn refresh(&mut self) -> Task<Message> {
        self.app.update(Message::Do(Action::ReloadData(self.tab)))
    }

    /// A load that the server has answered already, but the app does not know
    /// that yet.
    fn slow_load(&mut self) -> Vec<Message> {
        let late = answers(self.refresh());
        assert_eq!(late.len(), 1, "{late:?}");
        assert!(self.data().query.running);
        late
    }

    /// Asks for other rows while a load is running.
    fn asks_again(&mut self) {
        self.filter("id > 1");
        assert!(answers(self.refresh()).is_empty(), "it waits");
    }

    fn filter(&mut self, text: &str) {
        self.type_in(Clause::Where, text);
    }

    fn type_in(&mut self, clause: Clause, text: &str) {
        let _ = self.app.update(Message::Clause {
            tab: self.tab,
            clause,
            edit: ClauseEdit::Do(paste(text)),
        });
    }

    /// Opens the dialog for a new row and fills it in.
    async fn new_row(&mut self, id: &str) {
        self.send(Message::Do(Action::AddRow(self.tab))).await;
        self.send(Message::RowEditor(RowEditorMessage::Line(0, id.into())))
            .await;
    }

    /// Saves the dialog. The app does not know the answer yet.
    fn slow_save(&mut self) -> Vec<Message> {
        let save = Message::RowEditor(RowEditorMessage::Save);
        let late = answers(self.app.update(save));
        assert_eq!(late.len(), 1, "{late:?}");
        late
    }

    /// Saves the dialog without a connection. The task makes one.
    fn waiting_save(&mut self) -> Task<Message> {
        let save = Message::RowEditor(RowEditorMessage::Save);
        self.app.update(save)
    }

    /// Whether the dialog still has a new row with this `id`, and what is wrong.
    fn typed(&self) -> (String, Option<&str>) {
        let editor = self.app.row_editor.as_ref().expect("the dialog");
        let Some(RowEdit::Insert { values, .. }) = editor.edit() else {
            panic!("a new row");
        };
        let error = match &editor.status {
            Status::Ready => None,
            Status::Failed(e) => Some(e.as_str()),
            _ => panic!("it is not saving"),
        };
        (format!("{values:?}"), error)
    }

    async fn disconnect(&mut self) {
        self.send(Message::Do(Action::Disconnect(self.conn))).await;
        assert!(!self.app.conns[&self.conn].is_connected());
    }

    /// Saves the connection with another host. It disconnects then.
    async fn move_to(&mut self, server: Option<Arc<FakeDatabase>>) {
        self.connector.switch(server);
        let edit = Action::EditConnection(self.conn);
        self.send(Message::Do(edit)).await;
        let host = DialogMessage::Host("db2.example".into());
        self.send(Message::Dialog(host)).await;
        self.send(Message::Dialog(DialogMessage::Save)).await;
        assert!(self.app.dialog.is_none());
    }

    async fn connect(&mut self) {
        self.send(Message::Do(Action::Connect(self.conn))).await;
    }

    fn data(&self) -> &DataTab {
        match &self.app.tab(self.tab).expect("the tab").kind {
            TabKind::Data(d) => d,
            _ => panic!("a data tab"),
        }
    }

    /// The `id` in view.
    fn shown(&self) -> String {
        let rows = &self.data().query.results[0].rows;
        let ids = with_off_ui(|off| rows.iter(off).map(|r| r[0].clone()).collect::<Vec<_>>());
        match &ids[..] {
            [Cell::Text(id)] => id.to_string(),
            other => panic!("one row: {other:?}"),
        }
    }

    /// The `id` of the row that a delete would be about.
    fn deletes(&mut self) -> Option<String> {
        let _ = self.app.update(Message::Do(Action::DeleteRow(self.tab, 0)));
        let (_, key, _) = self.app.confirm_delete.take()?;
        Some(key.label())
    }

    fn connects(&self) -> usize {
        self.connector.connects.lock().unwrap().len()
    }

    fn asked(&self) -> usize {
        self.old.executed.lock().unwrap().len()
    }

    /// The load that waited is gone, and the tab says that its rows are not
    /// those of the filter.
    fn assert_did_not_load(&self, connects: usize) {
        assert_eq!(self.connects(), connects, "does not connect again");
        assert_eq!(self.asked(), 1, "only the first one");
        assert!(!self.data().query.running);
        assert!(!self.app.conns[&self.conn].is_connected());
    }
}

#[tokio::test]
async fn a_load_that_waits_does_not_connect_again_after_a_disconnect() {
    let mut desk = Desk::new().await;
    let late = desk.slow_load();
    desk.asks_again();
    desk.disconnect().await;
    desk.tell(late).await;
    desk.assert_did_not_load(1);
    assert_eq!(logged(&desk.app, "Nothing was loaded"), 1);
    assert_eq!(desk.data().from_before(), Some(FromBefore::NotApplied));
}

/// The user asked for it after they clicked Disconnect, so it connects again. What
/// is still to come of the older connection says nothing about it.
#[tokio::test]
async fn a_load_asked_for_while_the_connection_closes_is_on_a_new_one() {
    let mut desk = Desk::new().await;
    let late = desk.slow_load();
    let disconnect = desk.app.update(Message::Do(Action::Disconnect(desk.conn)));
    desk.connector.switch(Some(server("new")));
    desk.filter("id > 1");
    let refresh = desk.refresh();
    settle_task(&mut desk.app, disconnect).await;
    desk.tell(late).await;
    assert!(desk.data().query.running);
    assert_eq!(desk.shown(), "old");
    assert_eq!(desk.deletes(), None);
    settle_task(&mut desk.app, refresh).await;
    assert_eq!((desk.shown(), desk.connects()), ("new".into(), 2));
    assert_eq!(desk.asked(), 1, "only the first one");
}

#[tokio::test]
async fn a_load_that_waits_does_not_go_to_another_server() {
    let mut desk = Desk::new().await;
    let new = server("new");
    let late = desk.slow_load();
    desk.asks_again();
    desk.move_to(Some(new.clone())).await;
    desk.tell(late).await;
    assert_eq!(*new.executed.lock().unwrap(), Vec::<String>::new());
    desk.assert_did_not_load(1);
    let toasts = &desk.app.toasts;
    let toast = toasts.iter().find(|t| t.title == "Nothing was loaded");
    let said = &toast.expect("says so").body;
    assert!(said.contains("The settings of Shop changed"), "{said}");
    assert!(desk.app.rows_outdated(desk.tab));
    assert_eq!(desk.deletes(), None);
}

#[tokio::test]
async fn a_load_that_waits_ends_with_a_connection_that_fails() {
    let mut desk = Desk::new().await;
    let late = desk.slow_load();
    desk.disconnect().await;
    desk.connector.switch(None);
    desk.filter("id > 1");
    let refresh = desk.refresh();
    assert!(desk.data().query.running, "it waits");
    settle_task(&mut desk.app, refresh).await;
    let error = desk.data().query.error_text().expect("an error");
    assert!(error.contains("No server in tests"), "{error}");
    desk.tell(late).await;
    desk.assert_did_not_load(2);
}

#[tokio::test]
async fn a_load_that_waits_does_not_start_while_quitting() {
    for asks_first in [true, false] {
        let mut desk = Desk::new().await;
        let result = Arc::new(row("1"));
        let export = LoadedExport {
            block: Block::all(&result),
            result,
            format: Format::Csv,
            options: csv(),
            path: "t.csv".into(),
            stop: Arc::default(),
        };
        let export = desk
            .app
            .update(Message::ExportLoadedTo(Some(Box::new(export))));
        let late = desk.slow_load();
        if asks_first {
            desk.asks_again();
        }
        desk.send(Message::CloseRequested).await;
        assert!(desk.app.finishing_export());
        if !asks_first {
            desk.asks_again();
        }
        desk.tell(late).await;
        assert_eq!(desk.asked(), 1, "{asks_first}");
        assert!(!desk.data().query.running);
        assert_eq!(logged(&desk.app, "Nothing was loaded"), 1);
        drop(export);
    }
}

/// The old server answers a load that the app gave up, when the new one has
/// answered already.
#[tokio::test]
async fn a_late_answer_does_not_replace_newer_rows() {
    let mut desk = Desk::new().await;
    let late = desk.slow_load();
    desk.move_to(None).await;
    desk.connect().await;
    assert!(!desk.data().query.running);
    desk.connector.switch(Some(server("new")));
    let refresh = desk.refresh();
    settle_task(&mut desk.app, refresh).await;
    assert_eq!(desk.shown(), "new");
    desk.tell(late).await;
    assert_eq!(desk.shown(), "new");
    assert!(!desk.app.rows_outdated(desk.tab));
    assert_eq!(desk.deletes().as_deref(), Some("id = new"));
}

/// The same, but the new one is still busy.
#[tokio::test]
async fn a_late_answer_does_not_end_a_newer_load() {
    for fails in [false, true] {
        let mut desk = Desk::new().await;
        let first = desk.refresh();
        // The server is gone when it asks.
        let mut first = Some(first);
        let late = if fails {
            None
        } else {
            first.take().map(answers)
        };
        desk.move_to(None).await;
        let late = late.unwrap_or_else(|| answers(first.take().expect("not sent yet")));
        desk.connect().await;
        desk.connector.switch(Some(server("new")));
        desk.type_in(Clause::OrderBy, "id DESC");
        let refresh = desk.refresh();
        let mut newer = Vec::new();
        for connected in answers(refresh) {
            newer.extend(answers(desk.app.update(connected)));
        }
        let before = desk.data().from_before();
        assert!(desk.data().query.running);

        desk.tell(late).await;
        assert!(desk.data().query.running, "{fails}: it still waits");
        assert_eq!(desk.data().from_before(), before);
        assert_eq!(desk.deletes(), None);
        let edit = desk.app.update(Message::Do(Action::EditRow(desk.tab, 0)));
        assert!(answers(edit).is_empty() && desk.app.row_editor.is_none());

        desk.tell(newer).await;
        assert!(!desk.data().query.running);
        assert_eq!(desk.data().query.error_text(), None);
        assert_eq!(desk.shown(), "new");
        assert_eq!(desk.data().from_before(), None);
        assert_eq!(desk.deletes().as_deref(), Some("id = new"));
    }
}

/// Closing the tab does not keep its late rows from going.
#[tokio::test]
async fn a_late_answer_for_a_closed_tab_does_nothing() {
    let mut desk = Desk::new().await;
    let late = desk.slow_load();
    desk.send(Message::Do(Action::CloseTab(desk.tab))).await;
    let logged = desk.app.log.len();
    desk.tell(late).await;
    assert!(desk.app.tabs.is_empty());
    assert_eq!(desk.app.log.len(), logged);
}

/// It waits for a password when the connection closes.
#[tokio::test]
async fn a_load_that_waits_for_a_password_ends_with_the_connection() {
    let mut desk = Desk::new().await;
    let mut cfg = desk.app.config.get(desk.conn).unwrap().clone();
    cfg.password = String::new();
    cfg.save_password = false;
    desk.app.config.upsert(cfg);
    let failed = Response::Connected(desk.conn, Err("No answer".into()));
    let _ = desk.app.update(Message::Worker(failed));
    let refresh = desk.refresh();
    assert!(desk.app.password_prompt.is_some());
    settle_task(&mut desk.app, refresh).await;
    assert!(desk.data().query.running);
    desk.disconnect().await;
    assert!(desk.app.password_prompt.is_none());
    assert!(!desk.data().query.running, "nobody will answer it");
}

/// The answer to a save comes when another row is being typed in the same tab.
#[tokio::test]
async fn a_late_answer_to_a_save_is_not_for_the_next_dialog() {
    for fails in [false, true] {
        let mut desk = Desk::new().await;
        desk.new_row("5").await;
        if fails {
            let error = DbError::Other("duplicate id".into());
            *desk.old.edit_error.lock().unwrap() = Some(error);
        }
        let late = desk.slow_save();
        desk.send(Message::RowEditor(RowEditorMessage::Cancel))
            .await;
        assert!(desk.app.row_editor.is_none());
        desk.new_row("6").await;
        let (values, error) = desk.typed();
        assert!(values.contains('6') && error.is_none(), "{values}");

        desk.tell(late).await;
        assert_eq!(desk.typed(), (values, None), "{fails}");
        // The first one is told all the same, and its row is there to see.
        let toast = desk.app.toasts.last().expect("says so");
        let title = if fails { "Saving failed" } else { "Saved" };
        assert_eq!(toast.title, title);
        assert_eq!(toast.body.contains("duplicate id"), fails);
        assert_eq!(logged(&desk.app, "duplicate id"), usize::from(fails));
        assert_eq!(desk.asked(), usize::from(!fails));

        // Its own answer does close it.
        let own = desk.slow_save();
        desk.tell(own).await;
        assert!(desk.app.row_editor.is_none());
    }
}

/// It was never sent, so Cancel stops it, and the next dialog hears nothing of it.
#[tokio::test]
async fn a_save_that_waited_for_a_connection_is_not_from_the_next_dialog() {
    let mut desk = Desk::new().await;
    desk.disconnect().await;
    desk.new_row("5").await;
    let connecting = desk.waiting_save();
    desk.send(Message::RowEditor(RowEditorMessage::Cancel))
        .await;
    desk.new_row("6").await;
    settle_task(&mut desk.app, connecting).await;
    assert!(desk.app.conns[&desk.conn].is_connected());
    assert_eq!(desk.edits(), 0);
    assert!(!desk.app.toasts.iter().any(|t| t.title == "Saved"));
    assert!(desk.typed().0.contains('6'));
}

/// Whoever cancels a save and does it again wants one row, also when it takes a
/// while to connect.
#[tokio::test]
async fn a_row_that_is_saved_again_after_cancel_is_added_once() {
    for connects in [true, false] {
        let mut desk = Desk::new().await;
        desk.disconnect().await;
        if !connects {
            desk.connector.switch(None);
        }
        desk.new_row("5").await;
        let connecting = desk.waiting_save();
        desk.send(Message::RowEditor(RowEditorMessage::Cancel))
            .await;
        desk.new_row("5").await;
        let again = desk.waiting_save();
        settle_task(&mut desk.app, connecting).await;
        settle_task(&mut desk.app, again).await;
        assert_eq!(desk.edits(), usize::from(connects));
        if connects {
            assert!(desk.app.row_editor.is_none());
            assert_eq!(desk.toast().0, "Saved");
        } else {
            assert!(desk.typed().1.is_some(), "the dialog says why");
        }
    }
}

/// Its dialog goes with the tab.
#[tokio::test]
async fn a_change_that_waits_for_a_connection_ends_with_its_tab() {
    for deletes in [false, true] {
        let mut desk = Desk::new().await;
        if deletes {
            desk.ask_to_delete();
        } else {
            desk.new_row("5").await;
        }
        desk.disconnect().await;
        let connecting = match deletes {
            true => desk.app.update(Message::ConfirmDelete),
            false => desk.waiting_save(),
        };
        desk.send(Message::Do(Action::CloseTab(desk.tab))).await;
        assert!(desk.app.tab(desk.tab).is_none());
        assert!(desk.app.row_editor.is_none(), "deletes: {deletes}");
        assert_eq!(desk.question(), (false, false), "deletes: {deletes}");
        settle_task(&mut desk.app, connecting).await;
        assert!(desk.app.conns[&desk.conn].is_connected());
        assert_eq!(desk.edits(), 0, "deletes: {deletes}");
    }
}

/// The rows are only read again where they came from.
#[tokio::test]
async fn a_late_save_does_not_connect_again() {
    for moves in [false, true] {
        let mut desk = Desk::new().await;
        let new = server("new");
        desk.new_row("5").await;
        let late = desk.slow_save();
        if moves {
            desk.move_to(Some(new.clone())).await;
            desk.connect().await;
        } else {
            desk.disconnect().await;
        }
        let connects = desk.connects();
        desk.tell(late).await;
        assert_eq!(desk.connects(), connects, "does not connect again");
        assert!(desk.app.toasts.iter().any(|t| t.title == "Saved"));
        assert_eq!(*new.executed.lock().unwrap(), Vec::<String>::new());
    }
}

impl Desk {
    fn ask_to_delete(&mut self) {
        let ask = Message::Do(Action::DeleteRow(self.tab, 0));
        let _ = self.app.update(ask);
        assert!(self.app.confirm_delete.is_some() && self.app.deleting.is_none());
    }

    /// Agrees to that. The app does not know the answer yet.
    fn slow_delete(&mut self) -> Vec<Message> {
        let late = answers(self.app.update(Message::ConfirmDelete));
        assert_eq!(late.len(), 1, "{late:?}");
        assert!(self.app.deleting.is_some());
        late
    }

    /// Whether the question is there, and whether it waits for the server.
    fn question(&self) -> (bool, bool) {
        (
            self.app.confirm_delete.is_some(),
            self.app.deleting.is_some(),
        )
    }

    /// From now on the server is gone.
    async fn fail_to_connect(&mut self) {
        self.connector.switch(None);
        self.connect().await;
    }

    fn toast(&self) -> (&str, &str) {
        let toast = self.app.toasts.last().expect("a notification");
        (&toast.title, &toast.body)
    }

    fn edits(&self) -> usize {
        self.old.edits.load(Ordering::SeqCst)
    }
}

/// The user closed the question, and asks for the same row again.
#[tokio::test]
async fn a_late_answer_to_a_delete_is_not_for_the_next_question() {
    for runs in [false, true] {
        let mut desk = Desk::new().await;
        desk.ask_to_delete();
        let late = desk.slow_delete();
        desk.send(Message::CancelDelete).await;
        assert_eq!(desk.question(), (false, false));
        desk.ask_to_delete();
        let own = if runs { desk.slow_delete() } else { Vec::new() };
        desk.tell(late).await;
        assert_eq!(desk.question(), (true, runs));
        assert_eq!(desk.toast().0, "Saved");
        // Its own answer does close it.
        desk.tell(own).await;
        assert_eq!(desk.question(), (!runs, false));
    }
}

/// A server that never answers does not keep the window from being used.
#[tokio::test]
async fn the_question_of_a_delete_can_be_closed_while_that_runs() {
    let mut desk = Desk::new().await;
    desk.ask_to_delete();
    let late = desk.slow_delete();
    let mut window = crate::window::Window::new(desk.app, (1200.0, 800.0));
    window.click("Close");
    assert!(window.app.confirm_delete.is_none() && window.app.deleting.is_none());
    desk.app = window.app;
    desk.tell(late).await;
    assert_eq!(desk.toast().0, "Saved");
}

/// The server has the row already when the connection closes and a new one fails. That
/// says nothing about the row: who saves again adds it twice.
#[tokio::test]
async fn a_failing_connection_does_not_fail_a_change_that_was_sent() {
    let mut desk = Desk::new().await;
    desk.new_row("5").await;
    let late = desk.slow_save();
    desk.disconnect().await;
    let says = |desk: &Desk| {
        let error = desk.typed().1.expect("says why").to_string();
        assert!(
            error.contains("not known whether the row was saved"),
            "{error}"
        );
    };
    says(&desk);
    desk.fail_to_connect().await;
    says(&desk);
    desk.tell(late).await;
    assert_eq!(desk.toast().0, "Saved");
    assert_eq!(desk.edits(), 1);

    let mut desk = Desk::new().await;
    desk.ask_to_delete();
    let late = desk.slow_delete();
    desk.disconnect().await;
    assert_eq!(desk.question(), (false, false));
    let told = |desk: &Desk| {
        let mut toasts = desk.app.toasts.iter();
        toasts.any(|t| t.title == "Maybe not deleted" && t.body.contains("not known"))
    };
    assert!(told(&desk));
    desk.fail_to_connect().await;
    desk.tell(late).await;
    assert_eq!(desk.question(), (false, false));
    assert_eq!(desk.toast().0, "Saved");
}

#[tokio::test]
async fn a_change_that_waits_for_a_connection_fails_with_it() {
    let mut desk = Desk::new().await;
    desk.disconnect().await;
    desk.connector.switch(None);
    desk.new_row("5").await;
    desk.send(Message::RowEditor(RowEditorMessage::Save)).await;
    let error = desk.typed().1.expect("says why").to_string();
    assert!(error.contains("No server in tests"), "{error}");
    assert!(!error.contains("not known"), "{error}");
    // It is not sent after all, and can be saved again.
    desk.connector.switch(Some(desk.old.clone()));
    desk.connect().await;
    assert_eq!(desk.edits(), 0);
    desk.send(Message::RowEditor(RowEditorMessage::Save)).await;
    assert!(desk.app.row_editor.is_none());
    assert_eq!(desk.edits(), 1);
}

#[tokio::test]
async fn a_change_with_an_unknown_end_says_so() {
    let gone = || Some(DbError::Unreachable("broken pipe".into()));
    let mut desk = Desk::new().await;
    desk.new_row("5").await;
    *desk.old.edit_error.lock().unwrap() = gone();
    desk.send(Message::RowEditor(RowEditorMessage::Save)).await;
    let error = desk.typed().1.expect("says why").to_string();
    assert!(
        error.contains("It is not known whether the row was saved"),
        "{error}"
    );
    assert!(error.contains("before you save it again"), "{error}");
    assert!(error.contains("broken pipe"), "{error}");
    assert_eq!(logged(&desk.app, "not known whether the row was saved"), 1);
    desk.send(Message::Escape).await;

    desk.ask_to_delete();
    *desk.old.edit_error.lock().unwrap() = gone();
    desk.send(Message::ConfirmDelete).await;
    assert_eq!(desk.question(), (false, false));
    let (title, body) = desk.toast();
    assert_eq!(title, "Maybe not deleted");
    assert!(
        body.contains("It is not known whether the row was deleted"),
        "{body}"
    );
}

/// It was never sent, so it can still be stopped.
#[tokio::test]
async fn a_delete_that_waits_for_a_connection_can_be_cancelled() {
    let mut desk = Desk::new().await;
    desk.ask_to_delete();
    desk.disconnect().await;
    let connecting = desk.app.update(Message::ConfirmDelete);
    desk.send(Message::CancelDelete).await;
    assert_eq!(desk.question(), (false, false));
    settle_task(&mut desk.app, connecting).await;
    assert!(desk.app.conns[&desk.conn].is_connected());
    assert_eq!(desk.edits(), 0);
}

/// The rows are only read again on an open connection.
#[tokio::test]
async fn rows_from_before_a_late_save_say_so() {
    let mut desk = Desk::new().await;
    desk.new_row("5").await;
    let late = desk.slow_save();
    desk.disconnect().await;
    assert_eq!(desk.data().from_before(), Some(FromBefore::Changed));
    desk.tell(late).await;
    assert_eq!(desk.data().from_before(), Some(FromBefore::Changed));
    let refresh = desk.refresh();
    settle_task(&mut desk.app, refresh).await;
    assert_eq!(desk.data().from_before(), None);
}

/// Too long to be read before the next frame. Ends with `last`.
fn long_filter(last: &str) -> String {
    let mut lines = vec!["id > 1"; 20_000];
    lines.push(last);
    lines.join("\nOR ")
}

impl Desk {
    /// Pastes a long text in a field and presses Enter. The app does not have the
    /// line yet.
    fn slow_paste(&mut self, clause: Clause, text: String) -> Vec<Message> {
        let paste = Message::Clause {
            tab: self.tab,
            clause,
            edit: ClauseEdit::Do(paste(text)),
        };
        let mut line = answers(self.app.update(paste));
        // The names for the suggestions are asked for as well.
        line.retain(|m| matches!(m, Message::Worker(Response::OnOneLine { .. })));
        assert_eq!(line.len(), 1);
        assert!(answers(self.refresh()).is_empty(), "not yet");
        assert_eq!(self.asked(), 0);
        line
    }
}

#[tokio::test]
async fn enter_during_a_long_paste_loads_once_it_is_there() {
    let mut desk = Desk::new().await;
    let line = desk.slow_paste(Clause::Where, long_filter("id = 5"));
    desk.tell(line).await;
    let asked = desk.old.executed.lock().unwrap().clone();
    assert_eq!(asked.len(), 1);
    assert!(asked[0].ends_with("OR id = 5 LIMIT 200"));
    assert!(!desk.data().query.running);

    // It was for that paste alone.
    let paste = Message::Clause {
        tab: desk.tab,
        clause: Clause::OrderBy,
        edit: ClauseEdit::Do(paste(long_filter("id"))),
    };
    desk.send(paste).await;
    assert_eq!(desk.asked(), 1);
}

#[tokio::test]
async fn enter_waits_for_the_pastes_of_both_fields() {
    let mut desk = Desk::new().await;
    let filter = desk.slow_paste(Clause::Where, long_filter("id = 5"));
    let order = desk.slow_paste(Clause::OrderBy, long_filter("id"));
    desk.tell(filter).await;
    assert_eq!(desk.asked(), 0);
    desk.tell(order).await;
    let asked = desk.old.executed.lock().unwrap().clone();
    assert_eq!(asked.len(), 1);
    assert!(asked[0].contains("OR id = 5 ORDER BY id > 1"));
}

#[tokio::test]
async fn enter_is_forgotten_with_the_paste_it_was_for() {
    // Refused: on one line it would mean something else.
    let mut desk = Desk::new().await;
    let line = desk.slow_paste(Clause::Where, long_filter("a = 'two\nlines'"));
    desk.tell(line).await;
    assert_eq!(desk.data().filter.text(), "");
    assert_eq!(desk.asked(), 0);

    // Also when the other field gets its paste, but a load that was asked for
    // before stays.
    let mut desk = Desk::new().await;
    let slow = desk.slow_load();
    desk.asks_again();
    desk.old.executed.lock().unwrap().clear();
    let refused = desk.slow_paste(Clause::Where, long_filter("a = 'two\nlines'"));
    let order = desk.slow_paste(Clause::OrderBy, long_filter("id"));
    desk.tell(refused).await;
    desk.tell(order).await;
    assert_eq!(desk.asked(), 0);
    desk.tell(slow).await;
    let asked = desk.old.executed.lock().unwrap().clone();
    assert_eq!(asked, ["SELECT * FROM shop.orders WHERE id > 1 LIMIT 200"]);

    // The app puts another order in the field, and loads that.
    let mut desk = Desk::new().await;
    let line = desk.slow_paste(Clause::OrderBy, long_filter("id"));
    desk.send(Message::SortColumn(desk.tab, 0)).await;
    desk.tell(line).await;
    assert_eq!(desk.asked(), 1);
    assert_eq!(desk.data().order_by.text(), "`id` ASC");
}

#[tokio::test]
async fn enter_during_a_paste_does_not_connect_again() {
    #[derive(Clone, Copy, Debug)]
    enum After {
        Disconnect,
        OtherHost,
        Failed,
        Quitting,
    }
    for after in [
        After::Disconnect,
        After::OtherHost,
        After::Failed,
        After::Quitting,
    ] {
        let mut desk = Desk::new().await;
        let new = server("new");
        if matches!(after, After::Failed) {
            desk.disconnect().await;
        }
        let line = desk.slow_paste(Clause::Where, long_filter("id = 5"));
        match after {
            After::Disconnect => desk.disconnect().await,
            After::OtherHost => desk.move_to(Some(new.clone())).await,
            After::Failed => {
                desk.connector.switch(None);
                desk.connect().await;
            }
            After::Quitting => {
                // What is still to be closed waits for the window.
                let _ = desk.app.update(Message::CloseRequested);
            }
        }
        let connects = desk.connects();
        desk.tell(line).await;
        assert_eq!(desk.connects(), connects, "{after:?}");
        assert_eq!((desk.asked(), new.executed.lock().unwrap().len()), (0, 0));
        assert!(!desk.data().query.running);
        assert_eq!(logged(&desk.app, "Nothing was loaded"), 1, "{after:?}");
        // The text is there, for the next Enter.
        assert!(desk.data().filter.text().ends_with("OR id = 5"));
    }
}

/// Does all of a change but the last step. That is the message it gives.
async fn prepare(app: &mut App, tab: u64, change: &str) -> Message {
    let ask = match change {
        "update" => Action::EditRow(tab, 0),
        "insert" => Action::AddRow(tab),
        _ => {
            let _ = app.update(Message::Do(Action::DeleteRow(tab, 0)));
            return Message::ConfirmDelete;
        }
    };
    for mut answer in answers(app.update(Message::Do(ask))) {
        // The server of a test has no single rows.
        if let Message::Worker(Response::RowFetched { result, .. }) = &mut answer {
            *result = Ok(vec![Cell::Text("1".into())]);
        }
        settle(app, answer).await;
    }
    let typed = Message::RowEditor(RowEditorMessage::Line(0, "2".into()));
    settle(app, typed).await;
    Message::RowEditor(RowEditorMessage::Save)
}

/// The rows that came by themselves can be from before the server made the change.
#[tokio::test]
async fn rows_may_be_old_after_a_change_with_an_unknown_end() {
    let gone = DbError::Unreachable("broken pipe".into());
    let refused = DbError::Query("no rights".into());
    for change in ["update", "insert", "delete"] {
        for (error, expected) in [(&gone, Some(FromBefore::Changed)), (&refused, None)] {
            let what = format!("{change}: {error}");
            let mut desk = Desk::new().await;
            let last = prepare(&mut desk.app, desk.tab, change).await;
            *desk.old.edit_error.lock().unwrap() = Some(error.clone());
            desk.send(last).await;
            desk.send(Message::Escape).await;
            assert_eq!(desk.edits(), 1, "{what}");
            assert_eq!(desk.data().from_before(), expected, "{what}");

            let window = crate::window::Window::new(desk.app, (1200.0, 800.0));
            let note = "Rows may be old, refresh";
            assert_eq!(window.shows(note), expected.is_some(), "{what}");
            desk.app = window.app;

            let refresh = desk.refresh();
            settle_task(&mut desk.app, refresh).await;
            assert_eq!(desk.data().from_before(), None, "{what}");
        }
    }
}

/// Those rows were asked for before anybody knew that the change had no answer.
#[tokio::test]
async fn a_load_that_was_running_does_not_make_the_rows_certain() {
    let mut desk = Desk::new().await;
    desk.new_row("5").await;
    *desk.old.edit_error.lock().unwrap() = Some(DbError::Unreachable("broken pipe".into()));
    let change = desk.slow_save();
    desk.send(Message::RowEditor(RowEditorMessage::Cancel))
        .await;
    let load = desk.slow_load();
    desk.tell(change).await;
    assert_eq!(desk.toast().0, "Maybe not saved");
    desk.tell(load).await;
    assert!(!desk.data().query.running);
    assert_eq!(desk.data().from_before(), Some(FromBefore::Changed));
}

/// The user is told at once that nobody knows, without any answer.
#[tokio::test]
async fn rows_may_be_old_when_the_connection_ends_during_a_change() {
    for change in ["update", "insert", "delete"] {
        let mut desk = Desk::new().await;
        let last = prepare(&mut desk.app, desk.tab, change).await;
        let _late = answers(desk.app.update(last));
        desk.disconnect().await;
        assert_eq!(logged_maybe(&desk), change == "delete", "{change}");
        assert_eq!(
            desk.data().from_before(),
            Some(FromBefore::Changed),
            "{change}"
        );
        // One that was never sent did nothing.
        let mut desk = Desk::new().await;
        let last = prepare(&mut desk.app, desk.tab, change).await;
        desk.disconnect().await;
        desk.connector.switch(None);
        desk.send(last).await;
        assert_eq!(desk.edits(), 0);
        assert_eq!(desk.data().from_before(), None, "{change}, not sent");
    }
}

/// Whether the log says it: an open dialog says it itself.
fn logged_maybe(desk: &Desk) -> bool {
    logged(&desk.app, "Maybe not deleted") == 1
}

/// The same table with the same row on two servers, each in a tab of its own.
struct TwoServers {
    app: App,
    /// The tab that is changed, and its server.
    own: (u64, Arc<FakeDatabase>),
    other: (u64, Arc<FakeDatabase>),
}

impl TwoServers {
    /// The tab on `own` is opened last, so it is in front.
    async fn new(own: &str, other: &str) -> Self {
        let servers = [other, own].map(|name| (name.to_string(), server("1")));
        let mut app = app_with(Ports {
            connector: Arc::new(FakeConnector::to_hosts(servers.clone().into())),
            ..datadam_core::testing::ports()
        });
        app.motion.enabled = false;
        // The list of connections is the same, whichever of them is changed.
        let mut names = [own, other];
        names.sort_unstable();
        let conns = [(1, names[0]), (2, names[1])].map(|(id, name)| {
            let mut connection = ConnectionConfig::new(DriverKind::MariaDb);
            connection.id = id;
            connection.name = name.into();
            connection.host = name.into();
            connection.password = "secret".into();
            app.config.upsert(connection);
            (name, id)
        });
        let mut tabs = Vec::new();
        for (name, server) in servers {
            let conn = conns.iter().find(|(n, _)| *n == name).unwrap().1;
            let open = Action::OpenData {
                conn,
                database: "shop".into(),
                table: "orders".into(),
            };
            settle(&mut app, Message::Do(open)).await;
            let tab = app.active_tab.unwrap();
            assert!(app.can_change_rows(tab), "{name}");
            server.executed.lock().unwrap().clear();
            tabs.push((tab, server));
        }
        let own = tabs.pop().unwrap();
        let other = tabs.pop().unwrap();
        assert_ne!(own.0, other.0);
        Self { app, own, other }
    }

    fn other_in_front(&mut self) {
        let other = Action::ActivateTab(self.other.0);
        let _ = self.app.update(Message::Do(other));
        assert_eq!(self.app.active_tab, Some(self.other.0));
    }

    /// How many rows each server changed: the own one, and the other.
    fn edits(&self) -> [usize; 2] {
        [&self.own, &self.other].map(|(_, server)| server.edits.load(Ordering::SeqCst))
    }

    /// How often each server was asked for rows.
    fn loads(&self) -> [usize; 2] {
        [&self.own, &self.other].map(|(_, server)| server.executed.lock().unwrap().len())
    }
}

/// The row with this key is on both servers, so a change on the wrong one works too.
#[tokio::test]
async fn a_change_goes_to_the_server_of_its_own_tab() {
    for (own, other) in [("Production", "Test"), ("Test", "Production")] {
        for change in ["update", "insert", "delete"] {
            for other_in_front in ["never", "before it is sent", "before the answer"] {
                let what = format!("{change} on {own}, {other} in front: {other_in_front}");
                let mut two = TwoServers::new(own, other).await;
                let last = prepare(&mut two.app, two.own.0, change).await;
                if other_in_front == "before it is sent" {
                    two.other_in_front();
                }
                let late = answers(two.app.update(last));
                assert_eq!(late.len(), 1, "{what}: {late:?}");
                assert_eq!(two.edits(), [1, 0], "{what}");
                if other_in_front == "before the answer" {
                    two.other_in_front();
                }
                for answer in late {
                    settle(&mut two.app, answer).await;
                }
                assert!(two.app.row_editor.is_none() && two.app.confirm_delete.is_none());
                assert_eq!(two.edits(), [1, 0], "{what}");
                assert_eq!(two.loads(), [1, 0], "{what}");
            }
        }
    }
}
