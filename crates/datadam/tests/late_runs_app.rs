//! Answers about SQL that come late: after the app gave the run up and another one
//! began, while it is about to close, or after its connection was deleted.

use std::future::poll_fn;
use std::pin::Pin;
use std::sync::Arc;
use std::task::Poll;

use datadam::app::{Action, App, Message, TabKind};
use datadam::worker::Response;
use datadam_core::domain::export::{Format, Options};
use datadam_core::domain::{
    Cell, ColumnMeta, ConnId, ConnectionConfig, Dialect, DriverKind, ResultSet,
};
use datadam_core::error::DbError;
use datadam_core::ports::Ports;
use datadam_core::testing::{FakeConnector, FakeDatabase, Held, HeldEnd, MemoryExports};
use datadam_core::usecase::export_all::ExportJob;
use iced::Task;
use iced::widget::text_editor::{Action as Edit, Edit as Change};

mod window;
use window::{Done, answers, app_with, run, run_sql};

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
    old: Arc<FakeDatabase>,
    connector: Arc<FakeConnector>,
    exports: Arc<MemoryExports>,
}

impl Desk {
    /// With `connected`, else nothing was sent to the server yet.
    async fn new(connected: bool) -> (Self, Task<Message>) {
        let old = server("old");
        let connector = Arc::new(FakeConnector::to(old.clone()));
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
            old,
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

const INSERTS: [&str; 2] = ["INSERT INTO t VALUES ('a')", "INSERT INTO t VALUES ('b')"];

/// What the server has not answered yet.
struct Slow {
    held: Arc<Held>,
    task: Pin<Box<dyn Future<Output = Done>>>,
}

impl Slow {
    /// Starts it, up to where the server has it.
    async fn start(server: &FakeDatabase, start: impl FnOnce() -> Task<Message>) -> Self {
        let held = Arc::new(Held::default());
        *server.held.lock().unwrap() = Some(held.clone());
        let mut task = Box::pin(run(start()));
        while server.held.lock().unwrap().is_some() {
            poll_fn(|cx| {
                assert!(task.as_mut().poll(cx).is_pending(), "it waits");
                Poll::Ready(())
            })
            .await;
            tokio::task::yield_now().await;
        }
        Self { held, task }
    }

    /// The answers, when it ends like this.
    async fn end(self, how: HeldEnd) -> Vec<Message> {
        self.held.end(how);
        self.task.await.messages
    }
}

impl Desk {
    async fn write(&mut self, sql: &str) {
        let paste = Edit::Edit(Change::Paste(Arc::new(sql.to_string())));
        for edit in [Edit::SelectAll, paste] {
            self.send(Message::Editor(self.tab, edit)).await;
        }
    }

    async fn run(&mut self, sql: &str) {
        self.write(sql).await;
        let task = run_sql(&mut self.app, self.tab, true);
        self.settle(task).await;
        assert!(!self.is_running());
    }

    /// Whether the app says that a transaction is open, and how many changes are
    /// in it.
    fn transaction(&self) -> (bool, usize) {
        let TabKind::Sql(s) = &self.app.tab(self.tab).unwrap().kind else {
            panic!("no SQL tab");
        };
        (s.tx.open, s.tx.statements)
    }

    fn ending(&self) -> Option<bool> {
        let TabKind::Sql(s) = &self.app.tab(self.tab).unwrap().kind else {
            panic!("no SQL tab");
        };
        s.ending
    }

    fn end_transaction(&mut self, commit: bool) -> Task<Message> {
        let tab = self.tab;
        self.app.update(Message::EndTransaction { tab, commit })
    }
}

fn ran(server: &FakeDatabase) -> Vec<String> {
    server.executed.lock().unwrap().clone()
}

fn broken_pipe() -> DbError {
    DbError::Unreachable("broken pipe".into())
}

/// A run outlives its connection, and by then the tab has a transaction on the next.
#[tokio::test]
async fn a_run_that_ends_late_leaves_the_new_transaction_open() {
    for end in [HeldEnd::Fails(broken_pipe()), HeldEnd::Panics] {
        let (mut desk, _) = Desk::new(true).await;
        let new = server("new");
        let old = desk.old.clone();
        let slow = Slow::start(&old, || run_sql(&mut desk.app, desk.tab, true)).await;
        desk.move_to(&new).await;
        desk.run(INSERTS[0]).await;
        assert_eq!(desk.transaction(), (true, 1));

        let late = slow.end(end.clone()).await;
        desk.tell(late).await;
        assert_eq!(desk.transaction(), (true, 1), "{end:?}");
        desk.run(INSERTS[1]).await;
        assert_eq!(desk.transaction(), (true, 2), "{end:?}");
        assert_eq!(
            ran(&new),
            ["START TRANSACTION", INSERTS[0], INSERTS[1]],
            "{end:?}"
        );
        let rollback = desk.end_transaction(false);
        desk.settle(rollback).await;
        assert_eq!(ran(&new).last().unwrap(), "ROLLBACK");
        assert_eq!(desk.transaction(), (false, 0));
    }
}

/// The answer to an old Commit or Rollback says nothing about a new transaction,
/// nor about a new Commit.
#[tokio::test]
async fn an_ending_that_is_late_leaves_the_new_transaction_open() {
    for commit in [true, false] {
        for end in [
            HeldEnd::Runs,
            HeldEnd::Fails(DbError::Other("no".into())),
            HeldEnd::Fails(broken_pipe()),
            HeldEnd::Panics,
        ] {
            let what = format!("commit: {commit}, {end:?}");
            let (mut desk, _) = Desk::new(true).await;
            let new = server("new");
            let old = desk.old.clone();
            desk.run("DELETE FROM t WHERE id = 1").await;
            assert_eq!(desk.transaction(), (true, 1));
            let slow = Slow::start(&old, || desk.end_transaction(commit)).await;
            assert_eq!(desk.ending(), Some(commit));
            // It asks first.
            desk.send(Message::Do(Action::Disconnect(desk.conn))).await;
            desk.send(Message::ConfirmDiscard).await;
            assert_eq!(desk.ending(), None);
            desk.connector.switch(Some(new.clone()));
            desk.send(Message::Do(Action::Connect(desk.conn))).await;
            desk.run(INSERTS[0]).await;
            desk.app.toasts.clear();

            let own = answers(desk.end_transaction(true));
            let late = slow.end(end).await;
            desk.tell(late).await;
            assert_eq!(desk.ending(), Some(true), "{what}");
            assert_eq!(desk.transaction(), (true, 1), "{what}");
            assert_eq!(desk.app.toasts.len(), 0, "{what}");
            let named = if commit { "commit" } else { "rollback" };
            assert_eq!(desk.logged(&format!("An earlier {named} ")), 1, "{what}");

            desk.tell(own).await;
            assert_eq!(desk.transaction(), (false, 0), "{what}");
            assert_eq!(desk.app.toasts.last().unwrap().title, "Committed");
            let expected = ["START TRANSACTION", INSERTS[0], "COMMIT"];
            assert_eq!(ran(&new), expected, "{what}");
        }
    }
}

/// The worker could not see that the transaction was open, so it takes the session
/// for an idle one. The app knows better.
#[tokio::test]
async fn nothing_of_a_transaction_runs_on_another_session() {
    let (mut desk, _) = Desk::new(true).await;
    let server = desk.old.clone();
    *server.probe_error.lock().unwrap() = Some(broken_pipe());
    desk.run(INSERTS[0]).await;
    assert_eq!(desk.transaction(), (true, 1));
    *server.probe_error.lock().unwrap() = Some(broken_pipe());
    desk.app.toasts.clear();

    desk.run(INSERTS[1]).await;
    assert_eq!(ran(&server), ["START TRANSACTION", INSERTS[0], "CLOSE"]);
    assert_eq!(desk.transaction(), (false, 0));
    let error = desk.query().error_text().expect("says why");
    assert!(error.contains("Nothing was run"), "{error}");
    let told = desk.app.toasts.iter().map(|t| t.body.as_str());
    let told: Vec<&str> = told.filter(|b| b.contains("session was closed")).collect();
    assert_eq!(told.len(), 1, "{told:?}");

    // And then it is a new one.
    desk.run(INSERTS[1]).await;
    assert_eq!(desk.transaction(), (true, 1));
    let expected = ["START TRANSACTION", INSERTS[1]];
    assert_eq!(ran(&server)[3..], expected);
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

/// Quitting waits for the settings that are being saved, and meanwhile the connection
/// comes that the SQL waited for.
#[tokio::test]
async fn sql_that_waits_for_a_connection_is_not_sent_while_quitting() {
    let (mut desk, connecting) = Desk::new(false).await;
    let running = run_sql(&mut desk.app, desk.tab, true);
    assert!(desk.is_running());
    let saving = desk.app.update(Message::ToggleMonoGrid);
    let _ = desk.app.update(Message::CloseRequested);
    desk.settle(connecting).await;
    desk.settle(running).await;
    assert_eq!(*desk.old.executed.lock().unwrap(), Vec::<String>::new());
    assert!(!desk.is_running());
    let error = desk.query().error_text().expect("says why");
    assert!(error.contains("about to close"), "{error}");
    drop(saving);
}

/// The server can be slow to close, and by then nobody knows the connection.
#[tokio::test]
async fn a_deleted_connection_does_not_come_back_with_a_late_answer() {
    let (mut desk, _) = Desk::new(true).await;
    let gone = answers(
        desk.app
            .update(Message::Do(Action::DeleteConnection(desk.conn))),
    );
    assert!(
        gone.iter()
            .any(|m| matches!(m, Message::Worker(Response::Disconnected(_))))
    );
    let said = (desk.app.log.len(), desk.app.toasts.len());
    desk.tell(gone).await;
    let conn = desk.conn;
    for late in [
        Response::Databases(conn, Ok(vec!["shop".into()])),
        Response::Databases(conn, Err("gone".into())),
        Response::Tables(conn, "shop".into(), Ok(Vec::new())),
        Response::Tables(conn, "shop".into(), Err("gone".into())),
    ] {
        desk.send(Message::Worker(late)).await;
    }
    assert!(!desk.app.conns.contains_key(&conn));
    assert_eq!(
        (desk.app.log.len(), desk.app.toasts.len()),
        said,
        "{:?}",
        desk.app.log
    );
    assert!(
        !desk
            .app
            .tabs
            .iter()
            .any(|t| matches!(t.kind, TabKind::Sql(_)))
    );
}
