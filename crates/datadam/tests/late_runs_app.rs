//! Answers about SQL that come late: after the app gave the run up and another one
//! began.

use std::sync::Arc;

use datadam::app::{Action, App, Message};
use datadam_core::domain::export::{Format, Options};
use datadam_core::domain::{
    Cell, ColumnMeta, ConnId, ConnectionConfig, Dialect, DriverKind, ResultSet,
};
use datadam_core::ports::Ports;
use datadam_core::testing::{FakeConnector, FakeDatabase, MemoryExports};
use datadam_core::usecase::export_all::ExportJob;
use iced::Task;

mod window;
use window::{answers, app_with, run, run_sql};

fn server(value: &str) -> Arc<FakeDatabase> {
    let mut server = FakeDatabase::default();
    server.result = ResultSet {
        columns: vec![ColumnMeta {
            name: "name".into(),
            type_name: "TEXT".into(),
            origin: None,
        }],
        rows: vec![vec![Cell::Text(value.into())]].into(),
        // For an export of all of them.
        truncated: true,
        ..ResultSet::default()
    };
    Arc::new(server)
}

/// A SQL tab on the old server. The app follows only what a test tells it.
struct Desk {
    app: App,
    conn: ConnId,
    tab: u64,
    connector: Arc<FakeConnector>,
    exports: Arc<MemoryExports>,
}

impl Desk {
    /// With `connected`, else nothing was sent to the server yet.
    async fn new(connected: bool) -> (Self, Task<Message>) {
        let old = server("old");
        let connector = Arc::new(FakeConnector::to(old));
        let exports = Arc::new(MemoryExports::default());
        let mut app = app_with(Ports {
            connector: connector.clone(),
            exports: exports.clone(),
            ..datadam_core::testing::ports()
        });
        app.motion.enabled = false;
        let mut cfg = ConnectionConfig::new(DriverKind::MariaDb);
        cfg.name = "Shop".into();
        cfg.password = "secret".into();
        let conn = cfg.id;
        app.config.upsert(cfg);
        let mut connecting = app.update(Message::Do(Action::OpenSql {
            conn,
            database: None,
            sql: "SELECT name FROM people".into(),
        }));
        let tab = app.active_tab.unwrap();
        let mut desk = Self {
            app,
            conn,
            tab,
            connector,
            exports,
        };
        if connected {
            desk.settle(connecting).await;
            connecting = Task::none();
        }
        (desk, connecting)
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

    /// A run that the server has answered, but the app does not know that yet.
    fn slow_run(&mut self) -> Vec<Message> {
        let late = answers(run_sql(&mut self.app, self.tab, true));
        assert_eq!(late.len(), 1, "{late:?}");
        assert!(self.is_running());
        late
    }

    /// The same for an export of all rows, to a file or the clipboard.
    fn slow_export(&mut self, path: Option<&str>) -> Vec<Message> {
        let ran = self.query().unread().expect("more rows");
        let job = ExportJob {
            sql: ran.sql.clone(),
            database: None,
            format: Format::Csv,
            options: Options {
                header: true,
                null: "",
                table: String::new(),
                dialect: Dialect::MySql,
            },
            path: path.map(Into::into),
            line_break: true,
            written: Arc::default(),
        };
        let job = Some(Box::new(job));
        let tab = self.tab;
        let late = answers(self.app.update(Message::ExportTo { tab, job }));
        assert_eq!(late.len(), 1, "{late:?}");
        assert!(self.is_running());
        late
    }

    /// The connection ends and a new one fails: the app gives the run up. After that
    /// it is connected with another server.
    async fn move_to(&mut self, new: &Arc<FakeDatabase>) {
        let disconnect = Action::Disconnect(self.conn);
        self.send(Message::Do(disconnect)).await;
        self.connector.switch(None);
        let connect = Message::Do(Action::Connect(self.conn));
        self.send(connect.clone()).await;
        assert!(!self.is_running());
        self.connector.switch(Some(new.clone()));
        self.send(connect).await;
        assert!(self.app.conns[&self.conn].is_connected());
    }

    fn query(&self) -> &datadam::app::QueryState {
        self.app.tab(self.tab).unwrap().kind.query().unwrap()
    }

    fn is_running(&self) -> bool {
        self.query().running
    }

    fn shown(&self) -> Option<String> {
        let rows = &self.query().selected_result()?.rows;
        match rows.cell(0, 0)? {
            Cell::Text(text) => Some(text.clone()),
            other => panic!("a text: {other:?}"),
        }
    }

    fn logged(&self, what: &str) -> usize {
        self.app.log.iter().filter(|l| l.contains(what)).count()
    }
}

#[tokio::test]
async fn a_late_answer_does_not_end_a_newer_run() {
    let (mut desk, _) = Desk::new(true).await;
    let new = server("new");
    let late = desk.slow_run();
    desk.move_to(&new).await;
    let own = desk.slow_run();
    desk.tell(late).await;
    assert!(desk.is_running(), "it still waits for the new server");
    assert_ne!(desk.shown().as_deref(), Some("old"));
    // It did run, so that is told.
    assert_eq!(desk.logged("An earlier run ended after all"), 1);
    desk.tell(own).await;
    assert!(!desk.is_running());
    assert_eq!(desk.shown().as_deref(), Some("new"));
}

#[tokio::test]
async fn a_late_answer_does_not_replace_a_newer_result() {
    let (mut desk, _) = Desk::new(true).await;
    let new = server("new");
    let late = desk.slow_run();
    desk.move_to(&new).await;
    let own = desk.slow_run();
    desk.tell(own).await;
    desk.tell(late).await;
    assert_eq!(desk.shown().as_deref(), Some("new"));
}

/// Nothing ran since, and then what the server says is better than what the app
/// thought.
#[tokio::test]
async fn a_late_answer_to_the_last_run_counts() {
    let (mut desk, _) = Desk::new(true).await;
    let late = desk.slow_run();
    desk.move_to(&server("new")).await;
    assert!(desk.query().error_text().is_some());
    desk.tell(late).await;
    assert_eq!(desk.query().error_text(), None);
    assert_eq!(desk.shown().as_deref(), Some("old"));
}

/// The file is there, and says so. But the tab does something else by now.
#[tokio::test]
async fn a_late_export_does_not_end_a_newer_run() {
    for path in [None, Some("t.csv")] {
        let (mut desk, _) = Desk::new(true).await;
        let new = server("new");
        let first = desk.slow_run();
        desk.tell(first).await;
        let late = desk.slow_export(path);
        desk.move_to(&new).await;
        let own = desk.slow_run();
        desk.tell(late).await;
        assert!(desk.is_running(), "{path:?}");
        assert_eq!(desk.logged("to t.csv"), usize::from(path.is_some()));
        assert_eq!(
            desk.exports.saved.lock().unwrap().len(),
            usize::from(path.is_some())
        );
        desk.tell(own).await;
        assert_eq!(desk.shown().as_deref(), Some("new"), "{path:?}");
        // Quitting does not wait for it any more.
        let _ = desk.app.update(Message::CloseRequested);
        assert!(!desk.app.finishing_export());
    }
}
