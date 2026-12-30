//! What can happen between Run and the answer of the worker, which reads the SQL
//! before anything runs.

use std::sync::Arc;
use std::time::Duration;

use datadam::app::{Action, App, DbChoice, Message, PendingDiscard, SqlTab, TabKind};
use datadam::ui::connection_dialog::DialogMessage;
use datadam::worker::Response;
use datadam_core::domain::{
    Cell, ColumnMeta, ConnId, ConnectionConfig, ConnectionMode, DriverKind, ResultSet,
};
use datadam_core::ports::Ports;
use datadam_core::testing::{FakeConnector, FakeDatabase};
use datadam_core::usecase::transaction::CommitMode;
use iced::Task;
use iced::widget::text_editor;

mod window;
use window::{answers, app_with, run};

const WRITE: &str = "UPDATE t SET a = 1 WHERE id = 1";
const EVERY_ROW: &str = "DELETE FROM t";
/// Before the first write: tabs commit when the user says so.
const BEGIN: &str = "START TRANSACTION";

struct Desk {
    app: App,
    conn: ConnId,
    tab: u64,
    server: Arc<FakeDatabase>,
    connector: Arc<FakeConnector>,
}

impl Desk {
    /// A SQL tab with `sql` on a connection that is not connected.
    async fn new(sql: &str) -> Self {
        let mut server = FakeDatabase::default();
        server.result = ResultSet {
            columns: vec![ColumnMeta {
                name: "id".into(),
                type_name: "INT".into(),
                origin: None,
            }],
            rows: vec![vec![Cell::Text("1".into())]].into(),
            truncated: true,
            ..ResultSet::default()
        };
        let server = Arc::new(server);
        let connector = Arc::new(FakeConnector::to(server.clone()));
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
            server,
            connector,
        };
        // Opening a tab connects.
        desk.tab = desk.open(sql).await;
        desk.send(Message::Do(Action::Disconnect(conn))).await;
        desk.connector.connects.lock().unwrap().clear();
        assert_eq!(desk.executed().len(), 0);
        desk
    }

    async fn connected(sql: &str) -> Self {
        let mut desk = Self::new(sql).await;
        desk.send(Message::Do(Action::Connect(desk.conn))).await;
        assert!(desk.app.conns[&desk.conn].is_connected());
        assert_eq!(desk.connects(), 1);
        desk
    }

    async fn open(&mut self, sql: &str) -> u64 {
        self.send(Message::Do(Action::OpenSql {
            conn: self.conn,
            database: None,
            sql: sql.into(),
        }))
        .await;
        self.app.active_tab.unwrap()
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

    /// Clicks Run in `tab`. The answer of the worker is on its way.
    fn click_in(&mut self, tab: u64) -> Message {
        let task = self.app.update(Message::Run { tab, script: true });
        let mut answers = answers(task);
        assert_eq!(answers.len(), 1, "{answers:?}");
        assert!(self.sql(tab).is_analysing());
        analysed(answers.remove(0))
    }

    fn click(&mut self) -> Message {
        self.click_in(self.tab)
    }

    fn type_sql(&mut self, sql: &str) {
        for action in [
            text_editor::Action::SelectAll,
            text_editor::Action::Edit(text_editor::Edit::Paste(Arc::new(sql.into()))),
        ] {
            let _ = self.app.update(Message::Editor(self.tab, action));
        }
    }

    /// Saves the connection with these changes, and says what follows.
    fn change(&mut self, changes: Vec<DialogMessage>) -> Task<Message> {
        let _ = self
            .app
            .update(Message::Do(Action::EditConnection(self.conn)));
        for change in changes {
            let _ = self.app.update(Message::Dialog(change));
        }
        self.app.update(Message::Dialog(DialogMessage::Save))
    }

    fn change_mode(&mut self, mode: ConnectionMode) {
        let _ = self.change(vec![DialogMessage::Mode(mode)]);
        assert_eq!(self.app.config.get(self.conn).unwrap().mode, mode);
        assert!(self.app.dialog.is_none());
    }

    fn sql(&self, tab: u64) -> &SqlTab {
        match &self.app.tab(tab).expect("the tab").kind {
            TabKind::Sql(s) => s,
            _ => panic!("a SQL tab"),
        }
    }

    fn error(&self) -> &str {
        self.sql(self.tab).query.error_text().expect("an error")
    }

    fn executed(&self) -> Vec<String> {
        self.server.executed.lock().unwrap().clone()
    }

    fn connects(&self) -> usize {
        self.connector.connects.lock().unwrap().len()
    }

    /// Nothing ran, and nothing will.
    fn assert_nothing_ran(&self) {
        assert_eq!(self.executed(), Vec::<String>::new());
        for tab in &self.app.tabs {
            assert!(!tab.kind.is_busy());
        }
        assert!(self.app.confirm_run.is_none());
    }

    /// Nothing ran because of other settings, and the user can see that.
    /// `connects` is how often it connected before.
    fn assert_settings_changed(&self, connects: usize) {
        self.assert_nothing_ran();
        assert_eq!(self.connects(), connects);
        let error = self.error();
        assert!(error.contains("The settings of Shop changed"), "{error}");
        assert!(error.contains("Nothing was run"), "{error}");
        assert!(self.logged(error) == 1, "{:?}", self.app.log);
        let toasts = &self.app.toasts;
        assert!(toasts.iter().any(|t| t.title == "Nothing was run"));
    }

    /// It asks about [`WRITE`], and only then runs it.
    async fn assert_asks(&mut self) {
        assert_eq!(self.executed().len(), 0);
        let asked = self.app.confirm_run.as_ref().expect("asks first");
        assert_eq!(asked.writes, [WRITE]);
        self.send(Message::ConfirmRun).await;
        assert_eq!(self.executed(), [BEGIN, WRITE]);
    }

    /// How many lines of the log have this in them.
    fn logged(&self, text: &str) -> usize {
        self.app.log.iter().filter(|l| l.contains(text)).count()
    }
}

fn analysed(message: Message) -> Message {
    assert!(
        matches!(message, Message::Worker(Response::Analysed { .. })),
        "{message:?}"
    );
    message
}

#[tokio::test]
async fn nothing_is_sent_before_the_analysis() {
    let mut desk = Desk::new(WRITE).await;
    let answer = desk.click();
    assert_eq!((desk.executed().len(), desk.connects()), (0, 0));
    assert!(!desk.sql(desk.tab).query.running);

    desk.send(answer).await;
    assert_eq!(desk.connects(), 1);
    assert_eq!(desk.executed(), [BEGIN, WRITE]);
    assert!(!desk.app.tab(desk.tab).unwrap().kind.is_busy());
}

#[tokio::test]
async fn the_old_result_stays_during_the_analysis() {
    let mut desk = Desk::connected("SELECT 1").await;
    let answer = desk.click();
    desk.send(answer).await;
    let old = desk.sql(desk.tab).query.results[0].clone();
    desk.type_sql("SELECT 2");
    let answer = desk.click();
    let query = &desk.sql(desk.tab).query;
    assert!(Arc::ptr_eq(&old, &query.results[0]) && query.shows_rows());
    assert!(!query.running && query.error.is_none());
    assert_eq!(query.last_sql, "SELECT 1");
    desk.send(answer).await;
    assert_eq!(desk.sql(desk.tab).query.last_sql, "SELECT 2");
}

/// What the user saw at the click is not what it would run on now: also when that
/// may do more, or is another server.
#[tokio::test]
async fn read_only_during_the_analysis_refuses() {
    for (before, after) in [
        (ConnectionMode::Normal, ConnectionMode::ReadOnly),
        (ConnectionMode::Cautious, ConnectionMode::ReadOnly),
        (ConnectionMode::ReadOnly, ConnectionMode::Normal),
        (ConnectionMode::ReadOnly, ConnectionMode::Cautious),
    ] {
        let mut desk = Desk::new(WRITE).await;
        desk.change_mode(before);
        let answer = desk.click();
        desk.change_mode(after);
        desk.send(answer).await;
        desk.assert_settings_changed(0);
    }
}

/// This disconnects, which the user did not ask for as such.
#[tokio::test]
async fn read_only_on_a_connected_server_runs_nothing_either() {
    let mut desk = Desk::connected(WRITE).await;
    let answer = desk.click();
    let saved = desk.change(vec![DialogMessage::Mode(ConnectionMode::ReadOnly)]);
    desk.send(answer).await;
    desk.settle(saved).await;
    desk.assert_settings_changed(1);
}

#[tokio::test]
async fn cautious_during_the_analysis_asks() {
    let mut desk = Desk::connected(WRITE).await;
    let answer = desk.click();
    desk.change_mode(ConnectionMode::Cautious);
    desk.send(answer).await;
    desk.assert_asks().await;
}

#[tokio::test]
async fn cautious_until_the_analysis_was_done_asks_as_well() {
    for connected in [true, false] {
        let mut desk = match connected {
            true => Desk::connected(WRITE).await,
            false => Desk::new(WRITE).await,
        };
        desk.change_mode(ConnectionMode::Cautious);
        let answer = desk.click();
        for mode in [
            ConnectionMode::Normal,
            ConnectionMode::Cautious,
            ConnectionMode::Normal,
        ] {
            desk.change_mode(mode);
        }
        desk.send(answer).await;
        desk.assert_asks().await;
    }
}

/// The question waits for the connection dialog, which takes away its reason.
#[tokio::test]
async fn a_question_that_waits_is_still_asked_in_another_mode() {
    let mut desk = Desk::connected(WRITE).await;
    desk.change_mode(ConnectionMode::Cautious);
    let answer = desk.click();
    let edit = Action::EditConnection(desk.conn);
    let _ = desk.app.update(Message::Do(edit));
    desk.send(answer).await;
    assert!(desk.app.confirm_run.is_none());
    let mode = DialogMessage::Mode(ConnectionMode::Normal);
    desk.send(Message::Dialog(mode)).await;
    desk.send(Message::Dialog(DialogMessage::Save)).await;
    assert_eq!(
        desk.app.config.get(desk.conn).unwrap().mode,
        ConnectionMode::Normal
    );
    desk.assert_asks().await;
}

#[tokio::test]
async fn a_disconnect_during_the_analysis_runs_nothing() {
    let mut desk = Desk::connected(WRITE).await;
    let answer = desk.click();
    let disconnect = desk.app.update(Message::Do(Action::Disconnect(desk.conn)));
    assert_eq!(desk.logged("Nothing was run"), 1);
    // Before the server is gone, and after it.
    desk.send(answer.clone()).await;
    desk.settle(disconnect).await;
    desk.send(answer).await;
    assert_eq!(desk.connects(), 1, "does not connect again");
    assert!(!desk.app.conns[&desk.conn].is_connected());
    assert!(!desk.executed().contains(&WRITE.to_string()));
    assert!(!desk.app.tab(desk.tab).unwrap().kind.is_busy());
}

#[tokio::test]
async fn closing_the_tab_during_the_analysis_runs_nothing() {
    let mut desk = Desk::connected(WRITE).await;
    let answer = desk.click();
    desk.send(Message::Do(Action::CloseTab(desk.tab))).await;
    desk.send(answer).await;
    assert!(!desk.executed().contains(&WRITE.to_string()));
    assert!(desk.app.tabs.is_empty());
}

#[tokio::test]
async fn text_typed_after_the_click_is_not_run() {
    let mut desk = Desk::connected("SELECT 1").await;
    let answer = desk.click();
    desk.type_sql(EVERY_ROW);
    // Also when it is read again.
    desk.change_mode(ConnectionMode::Cautious);
    desk.send(answer).await;
    assert!(desk.app.confirm_run.is_none());
    assert_eq!(desk.executed(), ["SELECT 1"]);
}

#[tokio::test]
async fn a_database_chosen_after_the_click_is_for_the_next_run() {
    let mut desk = Desk::connected(EVERY_ROW).await;
    let tab = desk.tab;
    let choose = |name: &str| Message::SetDatabase(tab, DbChoice(Some(name.into())));
    let _ = desk.app.update(choose("shop"));
    let answer = desk.click();
    let _ = desk.app.update(choose("archive"));
    desk.send(answer).await;
    let asked = desk.app.confirm_run.as_ref().expect("asks first");
    assert_eq!(asked.database.as_deref(), Some("shop"));
}

#[tokio::test]
async fn a_second_click_is_no_second_run() {
    let mut desk = Desk::connected(WRITE).await;
    let answer = desk.click();
    let tab = desk.tab;
    let second = desk.app.update(Message::Run { tab, script: true });
    assert!(answers(second).is_empty());
    desk.send(answer.clone()).await;
    desk.send(answer).await;
    assert_eq!(desk.executed(), [BEGIN, WRITE]);
}

#[tokio::test]
async fn sql_that_could_not_be_read_does_not_run() {
    let mut desk = Desk::connected(WRITE).await;
    let Message::Worker(Response::Analysed { tab, number, .. }) = desk.click() else {
        panic!("an analysis");
    };
    desk.app.toasts.clear();
    let failed = Response::Analysed {
        tab,
        number,
        found: Err("Something went wrong in Datadam".into()),
    };
    desk.send(Message::Worker(failed)).await;
    desk.assert_nothing_ran();
    let toast = desk.app.toasts.last().expect("says so");
    assert_eq!(toast.title, "Nothing was run");
    // And the next one runs.
    let answer = desk.click();
    desk.send(answer).await;
    assert_eq!(desk.executed(), [BEGIN, WRITE]);
}

#[tokio::test]
async fn one_question_does_not_replace_another() {
    let mut desk = Desk::connected(EVERY_ROW).await;
    let first = desk.tab;
    let second = desk.open("DELETE FROM u").await;
    let answers = [desk.click_in(first), desk.click_in(second)];
    for answer in answers {
        desk.send(answer).await;
    }
    assert_eq!(desk.app.confirm_run.as_ref().unwrap().tab, first);
    desk.send(Message::ConfirmRun).await;
    assert_eq!(desk.executed(), [BEGIN, EVERY_ROW]);
    assert_eq!(desk.app.confirm_run.as_ref().unwrap().tab, second);
    desk.send(Message::CancelRun).await;
    assert_eq!(desk.executed(), [BEGIN, EVERY_ROW]);
    assert!(!desk.sql(second).is_analysing());
}

/// The same, but then the connection has other settings.
#[tokio::test]
async fn a_question_that_waits_is_not_asked_with_other_settings() {
    for change in [
        DialogMessage::Mode(ConnectionMode::ReadOnly),
        DialogMessage::Host("db2.example".into()),
    ] {
        let mut desk = Desk::new(EVERY_ROW).await;
        let answer = desk.click();
        let edit = Action::EditConnection(desk.conn);
        let _ = desk.app.update(Message::Do(edit));
        desk.send(answer).await;
        assert!(desk.app.confirm_run.is_none() && desk.app.dialog.is_some());
        desk.send(Message::Dialog(change)).await;
        desk.send(Message::Dialog(DialogMessage::Save)).await;
        desk.assert_settings_changed(0);
    }
}

/// Agreeing to disconnect says which transactions are lost.
#[tokio::test]
async fn nothing_starts_during_the_question_to_disconnect() {
    for agree in [true, false] {
        let mut desk = Desk::connected(WRITE).await;
        let answer = desk.click();
        desk.send(answer).await;
        assert!(desk.sql(desk.tab).tx.open);
        let other = desk.open("SELECT 2").await;
        let answer = desk.click_in(other);
        let disconnect = Action::Disconnect(desk.conn);
        desk.send(Message::Do(disconnect)).await;
        assert!(matches!(
            desk.app.confirm_discard,
            Some(PendingDiscard::Disconnect(_))
        ));
        desk.send(answer).await;
        assert!(!desk.executed().contains(&"SELECT 2".to_string()));
        desk.send(if agree {
            Message::ConfirmDiscard
        } else {
            Message::CancelDiscard
        })
        .await;
        let ran = desk.executed().contains(&"SELECT 2".to_string());
        assert_eq!((ran, desk.connects()), (!agree, 1));
        assert!(!desk.sql(other).is_analysing());
    }
}

/// What was asked to run before Commit belongs in the transaction, and in the
/// commit mode of that moment.
#[tokio::test]
async fn the_transaction_stays_as_it_is_during_the_analysis() {
    let mut desk = Desk::connected(WRITE).await;
    let tab = desk.tab;
    let answer = desk.click();
    let _ = desk.app.update(Message::ToggleCommitMode(tab));
    assert_eq!(desk.sql(tab).commit_mode, CommitMode::Manual);
    desk.send(answer).await;
    assert_eq!(desk.executed(), [BEGIN, WRITE]);
    assert!(desk.sql(tab).tx.open);

    let answer = desk.click();
    for commit in [true, false] {
        desk.send(Message::EndTransaction { tab, commit }).await;
    }
    assert_eq!(desk.executed(), [BEGIN, WRITE]);
    desk.send(answer).await;
    assert_eq!(desk.executed(), [BEGIN, WRITE, WRITE]);
    assert!(desk.sql(tab).tx.open);
}

#[tokio::test]
async fn quitting_during_the_analysis_runs_nothing() {
    let mut desk = Desk::connected(WRITE).await;
    let answer = desk.click();
    let _closing = desk.app.update(Message::CloseRequested);
    assert_eq!(desk.logged("Nothing was run"), 1);
    desk.send(answer).await;
    desk.assert_nothing_ran();
    let tab = desk.tab;
    let run = desk.app.update(Message::Run { tab, script: true });
    assert!(answers(run).is_empty());
}

/// Then the run would have failed as well, and the user is not asked to connect
/// or for a password again.
#[tokio::test]
async fn a_connection_that_fails_during_the_analysis_fails_the_run() {
    let mut desk = Desk::new(WRITE).await;
    let answer = desk.click();
    let failed = Response::Connected(desk.conn, Err("No answer".into()));
    let _ = desk.app.update(Message::Worker(failed));
    assert!(desk.error().contains("No answer"), "{}", desk.error());
    desk.send(answer).await;
    desk.assert_nothing_ran();
    assert_eq!(desk.connects(), 0);
}

/// Run was clicked while the connection was closing.
#[tokio::test]
async fn a_connection_that_closes_during_the_analysis_fails_the_run() {
    let mut desk = Desk::connected(WRITE).await;
    let disconnect = desk.app.update(Message::Do(Action::Disconnect(desk.conn)));
    let answer = desk.click();
    desk.settle(disconnect).await;
    assert!(desk.error().contains("connect again"), "{}", desk.error());
    desk.send(answer).await;
    desk.assert_nothing_ran();
    assert_eq!(desk.connects(), 1);
}

/// The answer comes while the user types the password.
#[tokio::test]
async fn a_password_that_is_typed_during_the_analysis_stays() {
    for submit in [true, false] {
        let mut desk = Desk::new("SELECT 1").await;
        let mut cfg = desk.app.config.get(desk.conn).unwrap().clone();
        cfg.password = String::new();
        cfg.save_password = false;
        desk.app.config.upsert(cfg);
        let answer = desk.click();
        desk.send(Message::Do(Action::Connect(desk.conn))).await;
        let _ = desk.app.update(Message::PromptInput("sec".into()));
        desk.send(answer).await;
        assert_eq!(desk.app.password_prompt.as_ref().unwrap().input, "sec");
        if submit {
            desk.send(Message::PromptSubmit).await;
            assert_eq!(desk.executed(), ["SELECT 1"]);
            assert_eq!(desk.connects(), 1);
        } else {
            desk.send(Message::PromptCancel).await;
            desk.assert_nothing_ran();
            assert!(desk.app.password_prompt.is_none());
        }
    }
}

/// The run was meant for the server of the click.
#[tokio::test]
async fn another_server_during_the_analysis_runs_nothing() {
    for connected in [true, false] {
        for change in [
            DialogMessage::Host("db2.example".into()),
            DialogMessage::User("other".into()),
            DialogMessage::Database("archive".into()),
        ] {
            let mut desk = match connected {
                true => Desk::connected(WRITE).await,
                false => Desk::new(WRITE).await,
            };
            let answer = desk.click();
            let saved = desk.change(vec![change]);
            desk.send(answer).await;
            desk.settle(saved).await;
            desk.assert_settings_changed(usize::from(connected));
        }
    }
}

/// Whatever the worker makes of the text by then.
#[tokio::test]
async fn other_settings_are_told_with_every_answer() {
    for found in [Ok(None), Err("Something went wrong in Datadam".to_string())] {
        let mut desk = Desk::new(WRITE).await;
        let Message::Worker(Response::Analysed { tab, number, .. }) = desk.click() else {
            panic!("an analysis");
        };
        let _ = desk.change(vec![DialogMessage::Host("db2.example".into())]);
        let answer = Response::Analysed { tab, number, found };
        desk.send(Message::Worker(answer)).await;
        desk.assert_settings_changed(0);
    }
}

/// To PostgreSQL this has a `WHERE`, to MySQL it is in a comment.
#[tokio::test]
async fn another_dialect_during_the_analysis_runs_nothing() {
    let mut desk = Desk::new("DELETE FROM t # WHERE id = 1").await;
    let _ = desk.change(vec![DialogMessage::Driver(DriverKind::Postgres)]);
    let answer = desk.click();
    let _ = desk.change(vec![DialogMessage::Driver(DriverKind::MySql)]);
    desk.send(answer).await;
    desk.assert_settings_changed(0);
}

#[tokio::test]
async fn the_rows_are_not_asked_again_during_the_analysis() {
    let mut desk = Desk::connected("SELECT 1").await;
    let answer = desk.click();
    desk.send(answer).await;
    let tab = desk.tab;
    let answer = desk.click();
    desk.send(Message::CopyResult(tab)).await;
    assert_eq!(desk.executed(), ["SELECT 1"]);
    desk.send(answer).await;
    assert_eq!(desk.executed(), ["SELECT 1", "SELECT 1"]);
}

/// A short text would only make the tab flicker.
#[tokio::test]
async fn the_tab_is_busy_when_the_analysis_takes_long() {
    let mut desk = Desk::connected("SELECT 1").await;
    let answer = desk.click();
    let begun = desk.app.motion.now;
    let _ = desk
        .app
        .update(Message::Frame(begun + Duration::from_millis(100)));
    assert!(!desk.sql(desk.tab).analysis_takes_long(desk.app.motion.now));
    let _ = desk
        .app
        .update(Message::Frame(begun + Duration::from_millis(200)));
    assert!(desk.sql(desk.tab).analysis_takes_long(desk.app.motion.now));
    // Run does nothing now.
    let settings = datadam::ui::style::settings();
    let mut ui = iced_test::Simulator::with_size(settings, (1280.0, 800.0), desk.app.view());
    let _ = ui.click("▶ Run");
    assert!(!ui.into_messages().any(|m| matches!(m, Message::Run { .. })));
    desk.send(answer).await;
    assert!(!desk.sql(desk.tab).is_analysing());
}
