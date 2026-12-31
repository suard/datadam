//! Answers about a table that come late: after a disconnect, after other
//! settings of the connection, or after a newer load.

use std::sync::Arc;

use datadam::app::{
    Action, App, Clause, ClauseEdit, DataTab, FromBefore, LoadedExport, Message, TabKind,
};
use datadam::ui::connection_dialog::DialogMessage;
use datadam_core::domain::export::{Block, Format, Options};
use datadam_core::domain::{
    Cell, ColumnInfo, ColumnMeta, ConnId, ConnectionConfig, Dialect, DriverKind, IndexInfo,
    ResultSet, TableStructure,
};
use datadam_core::ports::Ports;
use datadam_core::testing::{FakeConnector, FakeDatabase, with_off_ui};
use iced::Task;
use iced::widget::text_editor::{Action as Edits, Edit};

mod window;
use window::{answers, app_with, run};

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
        columns: vec![ColumnMeta {
            name: "id".into(),
            type_name: "INT".into(),
            origin: None,
        }],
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
        let mut cfg = ConnectionConfig::new(DriverKind::MariaDb);
        cfg.name = "Shop".into();
        cfg.password = "secret".into();
        let conn = cfg.id;
        app.config.upsert(cfg);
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
        let task = self.app.update(message);
        self.settle(task).await;
    }

    async fn settle(&mut self, task: Task<Message>) {
        let mut tasks = vec![task];
        while let Some(task) = tasks.pop() {
            for message in run(task).await.messages {
                tasks.push(self.app.update(message));
            }
        }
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
            edit: ClauseEdit::Do(Edits::Edit(Edit::Paste(Arc::new(text.into())))),
        });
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

    fn logged(&self, text: &str) -> usize {
        self.app.log.iter().filter(|l| l.contains(text)).count()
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
    assert_eq!(desk.logged("Nothing was loaded"), 1);
    assert_eq!(desk.data().from_before(), Some(FromBefore::NotApplied));
}

/// The user asked for it after they clicked Disconnect, but before it was done.
#[tokio::test]
async fn a_load_asked_for_while_the_connection_closes_does_not_connect_again() {
    let mut desk = Desk::new().await;
    let late = desk.slow_load();
    let disconnect = desk.app.update(Message::Do(Action::Disconnect(desk.conn)));
    desk.asks_again();
    desk.settle(disconnect).await;
    desk.tell(late).await;
    desk.assert_did_not_load(1);
    assert_eq!(desk.logged("Nothing was loaded"), 1);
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
    desk.asks_again();
    desk.connector.switch(None);
    desk.connect().await;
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
            options: Options {
                header: true,
                null: "",
                table: String::new(),
                dialect: Dialect::MySql,
            },
            path: "t.csv".into(),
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
        assert_eq!(desk.logged("Nothing was loaded"), 1);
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
    desk.settle(refresh).await;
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
    let disconnect = desk.app.update(Message::Do(Action::Disconnect(desk.conn)));
    let failed = datadam::worker::Response::Connected(desk.conn, Err("No answer".into()));
    let _ = desk.app.update(Message::Worker(failed));
    let refresh = desk.refresh();
    assert!(desk.app.password_prompt.is_some());
    desk.settle(refresh).await;
    assert!(desk.data().query.running);
    desk.settle(disconnect).await;
    assert!(!desk.data().query.running, "nobody will answer it");
}
