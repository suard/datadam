//! Deleting a connection and saving an edited one: both ask first when that
//! would roll back an open transaction. Also what happens when a password is
//! lost or not saved. The worker does what the app asks, on a fake server.

use crate::window::{app_with, paste, query_done, settle, settle_task};

use std::sync::Arc;

use datadam::app::{
    Action, App, Clause, ClauseEdit, ConnStatus, Load, Menu, Message, PendingDiscard, TabKind,
};
use datadam::ui::connection_dialog::{DialogMessage, Paste, TestState};
use datadam::ui::row_editor::Status;
use datadam::worker::{NoPassword, Response};
use datadam_core::domain::AppConfig;
use datadam_core::domain::{Cell, ColumnInfo, IndexInfo, ResultSet, TableStructure};
use datadam_core::domain::{ConnId, ConnectionConfig, ConnectionMode, DriverKind};
use datadam_core::error::{ConfigError, SecretError};
use datadam_core::ports::{ConfigStore, Ports};
use datadam_core::testing::{
    FakeConnector, FakeDatabase, MemoryConfig, MemorySecrets, column_meta,
};
use iced::Task;
use iced_test::futures::futures::StreamExt;
use iced_test::runtime::{Action as RuntimeAction, task};

const UPDATE: &str = "UPDATE t SET a = 1 WHERE id = 1";

struct Setup {
    app: App,
    /// The connection that is deleted.
    shop: ConnId,
    database: Arc<FakeDatabase>,
    connector: Arc<FakeConnector>,
    secrets: Arc<MemorySecrets>,
    config: Arc<MemoryConfig>,
}

/// An app with two saved connections, "Shop" and "Blog", and their passwords.
fn setup() -> Setup {
    setup_on(FakeDatabase::default())
}

fn setup_on(database: FakeDatabase) -> Setup {
    let database = Arc::new(database);
    let secrets = Arc::new(MemorySecrets::default());
    let config = Arc::new(MemoryConfig::default());
    let mut shop = 0;
    for name in ["Blog", "Shop"] {
        let mut c = ConnectionConfig::new(DriverKind::MariaDb);
        c.name = name.into();
        c.save_password = true;
        shop = c.id;
        let mut passwords = secrets.passwords.lock().unwrap();
        passwords.insert(c.id, "secret".into());
        config.saved.lock().unwrap().upsert(c);
    }
    let connector = Arc::new(FakeConnector::to(database.clone()));
    let mut app = app_with(Ports {
        connector: connector.clone(),
        secrets: secrets.clone(),
        config: config.clone(),
        ..datadam_core::testing::ports()
    });
    app.motion.enabled = false;
    Setup {
        app,
        shop,
        database,
        connector,
        secrets,
        config,
    }
}

impl Setup {
    /// Sends a message, and lets the worker and the app follow it to the end.
    async fn send(&mut self, message: Message) {
        settle(&mut self.app, message).await;
    }

    async fn settle(&mut self, task: Task<Message>) {
        settle_task(&mut self.app, task).await;
    }

    /// Opens a SQL tab on a connection and runs `sql` in it.
    async fn run(&mut self, conn: ConnId, sql: &str) -> u64 {
        self.send(Message::Do(Action::OpenSql {
            conn,
            database: None,
            sql: sql.into(),
        }))
        .await;
        let tab = self.app.active_tab.unwrap();
        self.send(Message::Run { tab, script: true }).await;
        tab
    }

    async fn delete(&mut self) {
        let delete = Action::DeleteConnection(self.shop);
        self.send(Message::Do(delete)).await;
    }

    fn blog(&self) -> ConnId {
        let blog = self.app.config.connections.iter();
        blog.map(|c| c.id).find(|id| *id != self.shop).unwrap()
    }

    fn in_transaction(&self, tab: u64) -> bool {
        let tab = self.app.tab(tab).expect("the tab is still there");
        matches!(&tab.kind, TabKind::Sql(s) if s.tx.open)
    }

    fn sent(&self, sql: &str) -> bool {
        self.database
            .executed
            .lock()
            .unwrap()
            .iter()
            .any(|s| s == sql)
    }

    fn has_password(&self) -> bool {
        self.secrets
            .passwords
            .lock()
            .unwrap()
            .contains_key(&self.shop)
    }

    fn assert_kept(&self) {
        assert!(self.app.config.get(self.shop).is_some());
        assert!(self.config.saved.lock().unwrap().get(self.shop).is_some());
        assert!(self.has_password());
        assert!(!self.sent("ROLLBACK") && !self.sent("CLOSE"));
    }

    fn assert_deleted(&self) {
        assert!(self.app.config.get(self.shop).is_none());
        assert!(self.config.saved.lock().unwrap().get(self.shop).is_none());
        assert!(!self.has_password());
        assert!(self.app.tabs.iter().all(|t| t.conn != self.shop));
        // The other connection is left alone.
        assert_eq!(self.config.saved.lock().unwrap().connections.len(), 1);
        assert_eq!(self.secrets.passwords.lock().unwrap().len(), 1);
    }

    fn shows(&self, text: &str) -> bool {
        self.simulator().find(text).is_ok()
    }

    fn simulator(&self) -> iced_test::Simulator<'_, Message> {
        let settings = datadam::ui::style::settings();
        iced_test::Simulator::with_size(settings, (1280.0, 800.0), self.app.view())
    }

    async fn click(&mut self, label: &str) {
        let mut ui = self.simulator();
        ui.click(label).unwrap_or_else(|e| panic!("{label}: {e}"));
        let messages: Vec<Message> = ui.into_messages().collect();
        for message in messages {
            self.send(message).await;
        }
    }
}

#[tokio::test]
async fn deleting_with_an_open_transaction_asks_first() {
    let mut s = setup();
    let tab = s.run(s.shop, UPDATE).await;
    assert!(s.in_transaction(tab));
    s.delete().await;
    s.assert_kept();
    assert!(s.in_transaction(tab));
    assert!(s.shows("Delete the connection?"));
    assert!(s.shows("The connection Shop is deleted and its tabs are closed."));
    assert!(
        s.shows("⚠ A transaction is still open. Its changes are lost unless you commit first.")
    );
    assert!(s.shows("SQL · Shop · 1 statement"));
}

#[tokio::test]
async fn the_question_counts_the_transactions_of_all_its_tabs() {
    let mut s = setup();
    let first = s.run(s.shop, UPDATE).await;
    let second = s.run(s.shop, UPDATE).await;
    let elsewhere = s.run(s.blog(), UPDATE).await;
    assert!(s.in_transaction(elsewhere));
    s.delete().await;
    let what = s.app.confirm_discard.expect("a question");
    assert_eq!(s.app.open_transactions(what), [first, second]);
    assert!(
        s.shows("⚠ 2 transactions are still open. Their changes are lost unless you commit first.")
    );
}

#[tokio::test]
async fn a_first_write_that_still_runs_asks_too() {
    let mut s = setup();
    let tab = s.run(s.shop, "SELECT 1").await;
    let paste = paste(format!("; {UPDATE}"));
    s.send(Message::Editor(tab, paste)).await;
    // The server has not answered yet.
    let _running = crate::window::run_sql(&mut s.app, tab, true);
    assert!(!s.in_transaction(tab));
    s.delete().await;
    assert!(s.app.confirm_discard.is_some());
    s.assert_kept();
}

#[tokio::test]
async fn cancel_and_escape_keep_everything_and_commit_still_works() {
    let mut s = setup();
    let tab = s.run(s.shop, UPDATE).await;
    s.delete().await;
    s.click("Cancel").await;
    assert!(s.app.confirm_discard.is_none());
    s.assert_kept();
    assert!(s.in_transaction(tab));

    s.delete().await;
    assert!(s.app.confirm_discard.is_some());
    s.send(Message::Escape).await;
    assert!(s.app.confirm_discard.is_none());
    s.assert_kept();
    assert!(s.in_transaction(tab));

    s.click("Commit").await;
    assert!(s.sent("COMMIT"));
    assert!(!s.in_transaction(tab));
}

#[tokio::test]
async fn agreeing_rolls_back_and_deletes() {
    let mut s = setup();
    let kept = s.run(s.blog(), "SELECT 1").await;
    s.run(s.shop, UPDATE).await;
    s.delete().await;
    s.click("Roll back and delete").await;
    assert!(s.app.confirm_discard.is_none());
    s.assert_deleted();
    assert!(s.sent("CLOSE") && !s.sent("COMMIT"));
    assert!(!*s.database.in_transaction.lock().unwrap());
    assert_eq!(s.app.active_tab, Some(kept));
}

#[tokio::test]
async fn deleting_without_an_open_transaction_does_not_ask() {
    let mut s = setup();
    s.run(s.shop, "SELECT 1").await;
    // This one is not lost: the connection it is on stays.
    let elsewhere = s.run(s.blog(), UPDATE).await;
    s.delete().await;
    assert!(s.app.confirm_discard.is_none());
    s.assert_deleted();
    assert!(s.in_transaction(elsewhere));
}

#[tokio::test]
async fn the_question_to_quit_replaces_this_one() {
    let mut s = setup();
    let tab = s.run(s.shop, UPDATE).await;
    s.delete().await;
    assert!(s.shows("Delete the connection?"));
    s.send(Message::QuitRequested(None)).await;
    assert_eq!(s.app.confirm_discard, Some(PendingDiscard::Quit));
    assert!(s.shows("Quit Datadam?") && !s.shows("Delete the connection?"));
    s.click("Cancel").await;
    assert!(s.app.confirm_discard.is_none());
    s.assert_kept();
    assert!(s.in_transaction(tab));
}

impl Setup {
    /// Opens the form of Shop and makes these changes in it.
    async fn edit(&mut self, changes: &[DialogMessage]) {
        let edit = Action::EditConnection(self.shop);
        self.send(Message::Do(edit)).await;
        for change in changes {
            self.send(Message::Dialog(change.clone())).await;
        }
    }

    async fn save(&mut self) {
        self.send(Message::Dialog(DialogMessage::Save)).await;
    }

    fn saved(&self) -> ConnectionConfig {
        let saved = self.config.saved.lock().unwrap();
        saved.get(self.shop).expect("the connection").clone()
    }

    fn password(&self) -> String {
        self.secrets.passwords.lock().unwrap()[&self.shop].clone()
    }

    fn is_connected(&self) -> bool {
        self.app.conns[&self.shop].is_connected()
    }
}

/// Changes that need a new session.
fn another_server() -> [DialogMessage; 3] {
    [
        DialogMessage::Name("Shop 2".into()),
        DialogMessage::Host("db2.example".into()),
        DialogMessage::Password("changed".into()),
    ]
}

#[tokio::test]
async fn saving_with_an_open_transaction_asks_first() {
    let mut s = setup();
    let tab = s.run(s.shop, UPDATE).await;
    s.edit(&another_server()).await;
    s.save().await;
    assert!(s.shows("Save the changes?"));
    assert!(s.shows("Saving disconnects from Shop: the changes need a new connection."));
    assert!(
        s.shows("⚠ A transaction is still open. Its changes are lost unless you commit first.")
    );
    assert!(s.shows("SQL · Shop · 1 statement"));
    s.assert_kept();
    assert_eq!(s.saved().name, "Shop");
    assert_eq!(s.password(), "secret");
    assert!(s.in_transaction(tab) && s.is_connected());
}

#[tokio::test]
async fn cancel_and_escape_go_back_to_the_form_as_it_was() {
    let mut s = setup();
    let tab = s.run(s.shop, UPDATE).await;
    s.edit(&another_server()).await;
    for escape in [false, true] {
        s.save().await;
        assert!(s.app.confirm_discard.is_some());
        let back = if escape {
            Message::Escape
        } else {
            Message::CancelDiscard
        };
        s.send(back).await;
        assert!(s.app.confirm_discard.is_none());
        let form = &s.app.dialog.as_ref().expect("the form").cfg;
        assert_eq!(
            (form.name.as_str(), form.host.as_str()),
            ("Shop 2", "db2.example")
        );
        s.assert_kept();
        assert_eq!(s.saved().name, "Shop");
        assert_eq!(s.password(), "secret");
        assert!(s.in_transaction(tab) && s.is_connected());
    }
    s.send(Message::Escape).await;
    assert!(s.app.dialog.is_none());
    s.click("Commit").await;
    assert!(s.sent("COMMIT") && !s.in_transaction(tab));
}

#[tokio::test]
async fn agreeing_saves_what_was_typed_and_disconnects() {
    let mut s = setup();
    let tab = s.run(s.shop, UPDATE).await;
    s.edit(&another_server()).await;
    s.save().await;
    s.send(Message::CancelDiscard).await;
    // The password is not in the form's config: it has to survive the question.
    s.save().await;
    s.click("Roll back and save").await;
    assert!(s.app.confirm_discard.is_none() && s.app.dialog.is_none());
    let saved = s.saved();
    assert_eq!(
        (saved.name.as_str(), saved.host.as_str()),
        ("Shop 2", "db2.example")
    );
    assert_eq!(s.password(), "changed");
    assert!(s.sent("CLOSE") && !s.sent("COMMIT"));
    assert!(!s.in_transaction(tab) && !s.is_connected());
}

#[tokio::test]
async fn saving_what_needs_no_new_session_keeps_the_transaction() {
    for change in [
        None,
        Some(DialogMessage::Name("Shop 2".into())),
        Some(DialogMessage::Mode(ConnectionMode::Cautious)),
    ] {
        let mut s = setup();
        let tab = s.run(s.shop, UPDATE).await;
        s.edit(change.as_slice()).await;
        s.save().await;
        assert!(s.app.confirm_discard.is_none(), "{change:?}");
        assert!(s.app.dialog.is_none(), "{change:?}");
        s.assert_kept();
        assert!(s.in_transaction(tab) && s.is_connected(), "{change:?}");
        match change {
            Some(DialogMessage::Name(name)) => assert_eq!(s.saved().name, name),
            Some(DialogMessage::Mode(mode)) => assert_eq!(s.saved().mode, mode),
            _ => {}
        }
    }
}

#[tokio::test]
async fn saving_without_an_open_transaction_disconnects_at_once() {
    let mut s = setup();
    s.run(s.shop, "SELECT 1").await;
    let elsewhere = s.run(s.blog(), UPDATE).await;
    s.edit(&another_server()).await;
    s.save().await;
    assert!(s.app.confirm_discard.is_none() && s.app.dialog.is_none());
    assert_eq!(s.saved().host, "db2.example");
    assert!(!s.is_connected());
    assert!(s.in_transaction(elsewhere));
}

#[tokio::test]
async fn cancelling_a_quit_during_the_question_leaves_the_form() {
    let mut s = setup();
    let tab = s.run(s.shop, UPDATE).await;
    s.edit(&another_server()).await;
    s.save().await;
    s.send(Message::QuitRequested(None)).await;
    assert_eq!(s.app.confirm_discard, Some(PendingDiscard::Quit));
    s.send(Message::CancelDiscard).await;
    let form = &s.app.dialog.as_ref().expect("the form").cfg;
    assert_eq!(form.host, "db2.example");
    s.assert_kept();
    assert!(s.in_transaction(tab));
}

/// Opens a SQL tab of Shop and runs `sql`. The server answers only when the
/// task that this returns is settled.
fn run_while_connecting(s: &mut Setup, sql: &str) -> (u64, Task<Message>) {
    let connecting = s.app.update(Message::Do(Action::OpenSql {
        conn: s.shop,
        database: None,
        sql: sql.into(),
    }));
    let tab = s.app.active_tab.unwrap();
    let run = crate::window::run_sql(&mut s.app, tab, true);
    (tab, Task::batch([connecting, run]))
}

#[tokio::test]
async fn a_server_from_before_the_saved_settings_is_not_used() {
    for change in [
        DialogMessage::Host("db2.example".into()),
        DialogMessage::Password("changed".into()),
        DialogMessage::Mode(ConnectionMode::ReadOnly),
    ] {
        let mut s = setup();
        let (tab, connecting) = run_while_connecting(&mut s, UPDATE);
        s.edit(std::slice::from_ref(&change)).await;
        s.save().await;
        assert!(s.app.dialog.is_none());
        s.settle(connecting).await;

        assert!(!s.is_connected(), "{change:?}");
        assert!(!s.sent(UPDATE) && !s.in_transaction(tab), "{change:?}");
        let query = s.app.tab(tab).unwrap().kind.query().unwrap();
        let error = query.error_text().expect("says why");
        assert!(!query.running);
        assert_eq!(
            error,
            "The settings of Shop changed while it was connecting. Nothing was run; connect again."
        );

        // Then it is the saved server.
        let connect = Action::Connect(s.shop);
        s.send(Message::Do(connect)).await;
        assert!(s.is_connected(), "{change:?}");
        let connects = s.connector.connects.lock().unwrap();
        let last = connects.last().unwrap();
        assert_eq!((&last.host, last.mode), (&s.saved().host, s.saved().mode));
        assert_eq!(last.password, s.password());
    }
}

#[tokio::test]
async fn a_change_the_server_does_not_see_keeps_the_new_connection() {
    let mut s = setup();
    let (tab, connecting) = run_while_connecting(&mut s, UPDATE);
    s.edit(&[DialogMessage::Name("Shop 2".into())]).await;
    s.save().await;
    s.settle(connecting).await;
    assert!(s.is_connected() && s.in_transaction(tab));
}

/// The answer to a connect that was given up can come during the next.
#[tokio::test]
async fn the_answer_of_an_older_connect_is_not_taken_for_the_new_one() {
    let mut s = setup();
    let connect = Action::Connect(s.shop);
    let old = s.app.update(Message::Do(connect.clone()));
    let disconnect = Action::Disconnect(s.shop);
    s.send(Message::Do(disconnect)).await;
    s.edit(&[DialogMessage::Host("db2.example".into())]).await;
    s.save().await;
    let new = s.app.update(Message::Do(connect));
    s.settle(old).await;
    assert!(!s.is_connected());
    s.settle(new).await;
    assert!(s.is_connected());
    let connects = s.connector.connects.lock().unwrap();
    assert_eq!(connects.last().unwrap().host, "db2.example");
}

#[tokio::test]
async fn a_connection_deleted_while_connecting_is_closed() {
    let mut s = setup();
    let before = Arc::strong_count(&s.database);
    let connect = Action::Connect(s.shop);
    let connecting = s.app.update(Message::Do(connect));
    s.delete().await;
    let said = s.app.log.len();
    s.settle(connecting).await;
    assert_eq!(Arc::strong_count(&s.database), before, "still open");
    assert!(!s.app.conns.get(&s.shop).is_some_and(|c| c.is_connected()));
    assert_eq!(s.app.log.len(), said, "{:?}", s.app.log);
    s.assert_deleted();
}

#[tokio::test]
async fn a_password_typed_and_emptied_again_keeps_the_saved_one() {
    let mut s = setup();
    let tab = s.run(s.shop, UPDATE).await;
    let typed = DialogMessage::Password("x".into());
    let emptied = DialogMessage::Password(String::new());
    s.edit(&[typed, emptied]).await;
    s.save().await;
    assert!(s.app.confirm_discard.is_none() && s.app.dialog.is_none());
    assert_eq!(s.password(), "secret");
    assert!(s.in_transaction(tab) && s.is_connected());
}

#[tokio::test]
async fn turning_off_saving_removes_the_password() {
    let mut s = setup();
    s.edit(&[DialogMessage::SavePassword(false)]).await;
    s.save().await;
    assert!(!s.has_password());
}

const LOST: &str =
    "The saved password can't be opened anymore; save it again in the connection's settings";
const SAVED: &str = "Saved in keychain — leave empty to keep";

impl Setup {
    /// From now on the saved password of this connection can't be opened.
    fn lose(&self, conn: ConnId) {
        self.secrets.lost.lock().unwrap().insert(conn);
    }

    async fn connect(&mut self, conn: ConnId) {
        self.send(Message::Do(Action::Connect(conn))).await;
    }

    /// Answers the question for a password.
    async fn answer(&mut self, password: &str) {
        self.send(Message::PromptInput(password.into())).await;
        self.send(Message::PromptSubmit).await;
    }

    /// The connection a password is asked for, and what is typed.
    fn asked(&self) -> Option<(ConnId, &str)> {
        let prompt = self.app.password_prompt.as_ref();
        prompt.map(|p| (p.conn, p.input.as_str()))
    }

    fn status(&self, conn: ConnId) -> &ConnStatus {
        &self.app.conns[&conn].status
    }

    /// The passwords that were sent to a server.
    fn sent_passwords(&self) -> Vec<String> {
        let connects = self.connector.connects.lock().unwrap();
        connects.iter().map(|c| c.password.clone()).collect()
    }

    /// The password of this connection is not saved.
    fn do_not_save(&mut self, conn: ConnId) {
        let mut cfg = self.app.config.get(conn).unwrap().clone();
        cfg.save_password = false;
        self.app.config.upsert(cfg);
    }

    /// The log lines that say that this connection's question has to wait.
    fn told_to_wait(&self, name: &str) -> usize {
        let line = format!("{name} is not connected: another password is being asked for");
        self.app.log.iter().filter(|l| l.contains(&line)).count()
    }
}

#[tokio::test]
async fn a_lost_password_is_asked_for() {
    let mut s = setup();
    s.lose(s.shop);
    s.connect(s.shop).await;
    assert_eq!(s.asked(), Some((s.shop, "")));
    assert!(s.shows(&format!(
        "{LOST}. The password is kept for this session only."
    )));
    assert_eq!(s.sent_passwords(), [""; 0]);
    s.answer("typed").await;
    assert!(s.is_connected());
    assert_eq!(s.sent_passwords(), ["typed"]);
}

#[tokio::test]
async fn saving_the_settings_stores_the_session_password_after_a_loss() {
    let mut s = setup();
    s.lose(s.shop);
    s.connect(s.shop).await;
    s.answer("typed").await;
    s.edit(&[]).await;
    s.save().await;
    assert_eq!(s.password(), "typed");
    assert!(s.secrets.lost.lock().unwrap().is_empty());
    assert!(s.is_connected());
}

#[tokio::test]
async fn saving_the_settings_without_a_loss_stores_nothing() {
    let mut s = setup();
    // The keychain is locked: the password in it is still good.
    let locked = SecretError::Other("locked".into());
    s.send(Message::Worker(Response::NeedPassword(
        s.shop,
        locked.into(),
    )))
    .await;
    s.answer("typed").await;
    s.edit(&[]).await;
    assert!(s.shows(SAVED));
    s.save().await;
    assert_eq!(s.password(), "secret");
}

#[tokio::test]
async fn saving_the_settings_after_a_loss_without_a_password_stores_nothing() {
    let mut s = setup();
    s.lose(s.shop);
    s.connect(s.shop).await;
    s.send(Message::PromptCancel).await;
    s.edit(&[DialogMessage::Name("Shop 2".into())]).await;
    s.save().await;
    assert_eq!(s.saved().name, "Shop 2");
    assert!(s.secrets.lost.lock().unwrap().contains(&s.shop));
    // It is still lost, so connecting asks again.
    s.connect(s.shop).await;
    assert_eq!(s.asked(), Some((s.shop, "")));
    assert_eq!(s.sent_passwords(), [""; 0]);
}

#[tokio::test]
async fn the_field_does_not_say_saved_after_a_loss() {
    let mut s = setup();
    s.edit(&[]).await;
    assert!(s.shows(SAVED));
    s.send(Message::Escape).await;

    s.lose(s.shop);
    s.connect(s.shop).await;
    s.answer("typed").await;
    s.edit(&[]).await;
    assert!(!s.shows(SAVED));
    s.save().await;
    s.edit(&[]).await;
    assert!(s.shows(SAVED));
}

#[tokio::test]
async fn a_loss_while_the_settings_are_open_counts_too() {
    let mut s = setup();
    s.lose(s.shop);
    let connecting = s.app.update(Message::Do(Action::Connect(s.shop)));
    s.edit(&[]).await;
    assert!(s.shows(SAVED));
    s.settle(connecting).await;
    s.answer("typed").await;
    assert!(s.app.dialog.is_some() && !s.shows(SAVED));
    s.save().await;
    assert_eq!(s.password(), "typed");
}

#[tokio::test]
async fn a_loss_of_one_connection_is_not_that_of_another() {
    let mut s = setup();
    s.lose(s.blog());
    s.edit(&[]).await;
    s.connect(s.blog()).await;
    s.send(Message::PromptCancel).await;
    assert!(s.shows(SAVED));
}

#[tokio::test]
async fn a_password_that_could_not_be_saved_is_still_lost() {
    let mut s = setup();
    s.lose(s.shop);
    s.connect(s.shop).await;
    s.answer("typed").await;
    s.refuse_saves(true);
    s.edit(&[]).await;
    s.save().await;
    s.edit(&[]).await;
    assert!(!s.shows(SAVED));
    s.refuse_saves(false);
    s.save().await;
    assert_eq!(s.password(), "typed");
}

#[tokio::test]
async fn testing_a_lost_password_asks_for_it() {
    // Also when the app does not know yet that it is lost.
    for known in [false, true] {
        let mut s = setup();
        s.lose(s.shop);
        if known {
            s.connect(s.shop).await;
            s.send(Message::PromptCancel).await;
        }
        s.edit(&[DialogMessage::Test]).await;
        let dialog = s.app.dialog.as_ref().unwrap();
        let TestState::Failed(error) = &dialog.test else {
            panic!("no error, known: {known}");
        };
        assert_eq!(*error, format!("{LOST}; type the password to test"));
        assert_eq!(s.sent_passwords(), [""; 0]);
    }
}

#[tokio::test]
async fn a_second_question_does_not_replace_the_first() {
    for saved in [true, false] {
        let mut s = setup();
        let blog = s.blog();
        s.lose(blog);
        s.lose(s.shop);
        s.connect(blog).await;
        s.send(Message::PromptInput("half".into())).await;
        if !saved {
            s.do_not_save(s.shop);
        }

        // Its tab waits for two things: the columns and the rows.
        s.send(Message::Do(Action::OpenData {
            conn: s.shop,
            database: "shop".into(),
            table: "orders".into(),
        }))
        .await;
        assert_eq!(s.asked(), Some((blog, "half")), "saved: {saved}");
        assert!(matches!(s.status(s.shop), ConnStatus::Disconnected));
        assert_eq!(s.told_to_wait("Shop"), 1, "{:?}", s.app.log);
        let tab = s.app.tab(s.app.active_tab.unwrap()).unwrap();
        let TabKind::Data(data) = &tab.kind else {
            panic!("a data tab");
        };
        assert!(!data.query.running && data.query.error.is_some());
        assert!(matches!(data.structure, Load::Failed(_)));

        // The first goes on, and then the second can be asked.
        s.answer("typed").await;
        assert!(s.app.conns[&blog].is_connected());
        assert_eq!(s.asked(), None);
        s.connect(s.shop).await;
        assert_eq!(s.asked(), Some((s.shop, "")));
        s.answer("other").await;
        assert!(s.is_connected());
        assert_eq!(s.sent_passwords(), ["typed", "other"]);
        // What waited was told so: it does not run after all.
        assert!(s.database.executed.lock().unwrap().is_empty());
    }
}

#[tokio::test]
async fn connections_that_connect_together_ask_one_question() {
    let mut s = setup();
    let blog = s.blog();
    s.lose(blog);
    s.lose(s.shop);
    let first = s.app.update(Message::Do(Action::Connect(blog)));
    let second = s.app.update(Message::Do(Action::Connect(s.shop)));
    s.settle(first).await;
    s.send(Message::PromptInput("half".into())).await;
    s.settle(second).await;
    assert_eq!(s.asked(), Some((blog, "half")));
    assert!(matches!(s.status(s.shop), ConnStatus::Disconnected));
    assert_eq!(s.told_to_wait("Shop"), 1, "{:?}", s.app.log);
    // The log says why, and only the first is being asked for.
    assert!(
        s.app
            .log
            .iter()
            .any(|l| l.contains(&format!("Shop: {LOST}")))
    );
    let asking = s
        .app
        .log
        .iter()
        .filter(|l| l.contains("asking for the password"));
    assert_eq!(asking.count(), 1);
    // Lost all the same: its settings do not say that it is saved.
    s.edit(&[]).await;
    assert!(!s.shows(SAVED));
}

#[tokio::test]
async fn a_connection_that_asks_again_replaces_its_own_question() {
    let mut s = setup();
    s.lose(s.shop);
    s.connect(s.shop).await;
    s.send(Message::PromptInput("half".into())).await;
    s.connect(s.shop).await;
    assert_eq!(s.asked(), Some((s.shop, "")));
    assert_eq!(s.told_to_wait("Shop"), 0);
}

/// The row editor opens only after it asked for its row.
#[tokio::test]
async fn a_row_that_cannot_be_fetched_during_another_question_says_so() {
    let mut s = setup();
    let blog = s.blog();
    s.connect(s.shop).await;
    s.send(Message::Do(Action::OpenData {
        conn: s.shop,
        database: "shop".into(),
        table: "orders".into(),
    }))
    .await;
    let tab = s.app.active_tab.unwrap();
    let id = ColumnInfo {
        name: "id".into(),
        column_type: "int".into(),
        nullable: false,
        key: "PRI".into(),
        default: None,
        extra: String::new(),
        comment: String::new(),
    };
    let structure = TableStructure {
        columns: vec![id],
        indexes: vec![IndexInfo {
            name: "PRIMARY".into(),
            columns: vec!["id".into()],
            unique: true,
            primary: true,
            index_type: "BTREE".into(),
        }],
        ddl: String::new(),
    };
    s.send(Message::Worker(Response::Structure(tab, Ok(structure))))
        .await;
    let rows = ResultSet {
        columns: vec![column_meta("id", "int")],
        rows: vec![vec![Cell::Text("1".into())]].into(),
        ..ResultSet::default()
    };
    s.send(query_done(tab, "", Ok(vec![rows]))).await;
    s.send(Message::Do(Action::Disconnect(s.shop))).await;
    s.do_not_save(s.shop);
    s.lose(blog);
    s.connect(blog).await;

    s.send(Message::Do(Action::EditRow(tab, 0))).await;
    assert_eq!(s.asked(), Some((blog, "")));
    let editor = s.app.row_editor.as_ref().expect("the row editor");
    assert!(matches!(editor.status, Status::LoadFailed(_)));
}

impl Setup {
    /// The store's answer to a connect with these settings.
    async fn answer_without(&mut self, sent: &ConnectionConfig, why: NoPassword) {
        self.send(Message::ConnectAnswered {
            sent: Box::new(sent.clone()),
            // Of the first connect in the test.
            attempt: 1,
            no_password: false,
            response: Response::NeedPassword(sent.id, why),
        })
        .await;
    }

    fn query_error(&self, tab: u64) -> Option<&str> {
        let query = self.app.tab(tab).unwrap().kind.query().unwrap();
        assert!(!query.running);
        query.error_text()
    }
}

const CHANGED: &str =
    "The settings of Shop changed while it was connecting. Nothing was run; connect again.";

#[tokio::test]
async fn a_loss_from_before_a_password_was_saved_does_not_count() {
    // Also when it is the same password as before, and when the store has not
    // said yet that it saved it.
    let lost = || NoPassword::Failed(SecretError::Lost);
    for (password, stored, why) in [
        ("new", true, lost()),
        ("secret", true, lost()),
        ("new", false, lost()),
        ("new", true, NoPassword::NotFound),
    ] {
        let mut s = setup();
        let sent = s.saved();
        // The keychain has not answered yet.
        let (tab, _connecting) = run_while_connecting(&mut s, UPDATE);
        s.edit(&[DialogMessage::Password(password.into())]).await;
        if stored {
            s.save().await;
            s.answer_without(&sent, why).await;
        } else {
            let saving = s.app.update(Message::Dialog(DialogMessage::Save));
            s.answer_without(&sent, why).await;
            s.settle(saving).await;
        }
        assert_eq!(s.asked(), None, "{password}, stored: {stored}");
        assert_eq!(s.query_error(tab), Some(CHANGED));
        assert!(matches!(s.status(s.shop), ConnStatus::Disconnected));
        s.edit(&[DialogMessage::Name("Shop 2".into())]).await;
        assert!(s.shows(SAVED));
        s.save().await;
        assert_eq!(s.password(), password);

        s.connect(s.shop).await;
        assert!(s.is_connected());
        assert_eq!(s.sent_passwords(), [password]);
    }
}

#[tokio::test]
async fn a_loss_with_older_settings_asks_only_at_the_next_connect() {
    let mut s = setup();
    s.lose(s.shop);
    let (tab, connecting) = run_while_connecting(&mut s, UPDATE);
    s.edit(&[DialogMessage::Host("db2.example".into())]).await;
    s.save().await;
    s.settle(connecting).await;
    assert_eq!(s.asked(), None);
    assert_eq!(s.query_error(tab), Some(CHANGED));
    s.edit(&[]).await;
    assert!(s.shows(SAVED));
    s.send(Message::Escape).await;

    // It is lost for these settings too.
    s.connect(s.shop).await;
    assert_eq!(s.asked(), Some((s.shop, "")));
    s.edit(&[]).await;
    assert!(!s.shows(SAVED));
}

/// What the user typed as the password would go to the other server, and so
/// would the SQL that was still waiting for the one before it.
#[tokio::test]
async fn waiting_sql_does_not_run_on_another_server_after_a_refusal() {
    let locked = SecretError::Unavailable("locked".into());
    for error in [refused(), locked] {
        let mut s = setup();
        s.edit(&[DialogMessage::Host("test.example.com".into())])
            .await;
        s.save().await;
        s.reading_fails(Some(error));
        let (tab, connecting) = run_while_connecting(&mut s, UPDATE);
        s.edit(&[
            DialogMessage::Host("production.example.com".into()),
            DialogMessage::Mode(ConnectionMode::Cautious),
        ])
        .await;
        s.save().await;
        s.settle(connecting).await;
        s.answer("typed").await;
        assert!(s.database.executed.lock().unwrap().is_empty());
        assert_eq!(s.query_error(tab), Some(CHANGED));
        assert!(!s.is_connected());

        // The next connect asks, for the server that is saved now.
        s.connect(s.shop).await;
        assert_eq!(s.asked(), Some((s.shop, "")));
        s.answer("typed").await;
        assert!(s.is_connected() && !s.sent(UPDATE));
        let connects = s.connector.connects.lock().unwrap();
        assert_eq!(connects.last().unwrap().host, "production.example.com");
    }
}

/// There can be a newer connection already when the answer comes.
#[tokio::test]
async fn a_late_loss_leaves_the_newer_connection_alone() {
    let mut s = setup();
    let sent = s.saved();
    let _connecting = s.app.update(Message::Do(Action::Connect(s.shop)));
    s.send(Message::Do(Action::Disconnect(s.shop))).await;
    s.edit(&[DialogMessage::Password("new".into())]).await;
    s.save().await;
    let tab = s.run(s.shop, UPDATE).await;
    s.answer_without(&sent, SecretError::Lost.into()).await;
    assert_eq!(s.asked(), None);
    assert!(s.is_connected() && s.in_transaction(tab));
    assert_eq!(s.query_error(tab), None);
}

/// How an older connect can end, when its answer comes at last.
#[derive(Debug, Clone, Copy)]
enum Late {
    Works,
    Fails,
    NeedsPassword,
}

impl Setup {
    /// Shop is connected with its second connect, and the first one is still out. Gives
    /// what that answers in the end. The settings are the same for both.
    async fn with_an_older_connect(&mut self, late: Late) -> Vec<Message> {
        let locked = SecretError::Unavailable("locked".into());
        self.reading_fails(matches!(late, Late::NeedsPassword).then_some(locked));
        if matches!(late, Late::Fails) {
            self.connector.switch(None);
        }
        let first = self.app.update(Message::Do(Action::Connect(self.shop)));
        let first = crate::window::answers(first);
        assert_eq!(first.len(), 1, "{first:?}");
        self.reading_fails(None);
        self.connector.switch(Some(self.database.clone()));
        self.send(Message::Do(Action::Disconnect(self.shop))).await;
        first
    }

    async fn tell(&mut self, answers: Vec<Message>) {
        for answer in answers {
            self.send(answer).await;
        }
    }

    fn said(&self) -> (usize, usize) {
        (self.app.log.len(), self.app.toasts.len())
    }
}

const ALL_LATE: [Late; 3] = [Late::Works, Late::Fails, Late::NeedsPassword];

#[tokio::test]
async fn an_older_connect_leaves_the_newer_connection_alone() {
    for late in ALL_LATE {
        let mut s = setup();
        let first = s.with_an_older_connect(late).await;
        let tab = s.run(s.shop, UPDATE).await;
        let said = s.said();
        s.tell(first).await;
        assert!(s.is_connected() && s.in_transaction(tab), "{late:?}");
        assert_eq!(s.query_error(tab), None);
        assert_eq!((s.asked(), s.said()), (None, said), "{late:?}");
        // It is the newer one that is used, also by the worker.
        let next = s.run(s.shop, "SELECT 2").await;
        assert_eq!(s.query_error(next), None, "{late:?}");
        assert!(s.sent("SELECT 2") && s.in_transaction(tab));
    }
}

/// The SQL waits for the newer connect. The answer to the older one says nothing
/// about it, and must not send it either.
#[tokio::test]
async fn an_older_connect_does_not_answer_for_the_one_that_is_out() {
    for late in ALL_LATE {
        let mut s = setup();
        let first = s.with_an_older_connect(late).await;
        let (tab, second) = run_while_connecting(&mut s, UPDATE);
        let said = s.said();
        s.tell(first).await;
        assert!(
            matches!(s.status(s.shop), ConnStatus::Connecting),
            "{late:?}"
        );
        assert!(s.app.tab(tab).unwrap().kind.query().unwrap().running);
        assert!(!s.sent(UPDATE), "{late:?}");
        assert_eq!((s.asked(), s.said()), (None, said), "{late:?}");
        s.settle(second).await;
        assert!(s.is_connected() && s.in_transaction(tab), "{late:?}");
        let ran = s.database.executed.lock().unwrap().clone();
        assert_eq!(ran.iter().filter(|sql| *sql == UPDATE).count(), 1);
    }
}

#[tokio::test]
async fn a_connect_that_was_given_up_changes_nothing() {
    for late in ALL_LATE {
        let mut s = setup();
        let first = s.with_an_older_connect(late).await;
        let said = s.said();
        s.tell(first).await;
        assert!(
            matches!(s.status(s.shop), ConnStatus::Disconnected),
            "{late:?}"
        );
        assert_eq!((s.asked(), s.said()), (None, said), "{late:?}");
    }
}

/// Its settings changed, or another server answered, so the app refuses it. By then a
/// Disconnect can be out already, that passed the connect on its way.
#[tokio::test]
async fn a_connection_that_is_refused_during_a_disconnect_does_not_stay_open() {
    let mut s = setup();
    let before = Arc::strong_count(&s.database);
    let connect = Action::Connect(s.shop);
    let connecting = s.app.update(Message::Do(connect));
    let disconnecting = s.app.update(Message::Do(Action::Disconnect(s.shop)));
    // The worker is done with it before the connection is there.
    let disconnected = crate::window::answers(disconnecting);
    s.edit(&[DialogMessage::Host("db2.example".into())]).await;
    s.save().await;
    s.settle(connecting).await;
    s.tell(disconnected).await;
    assert_eq!(Arc::strong_count(&s.database), before, "still open");
    assert!(matches!(s.status(s.shop), ConnStatus::Disconnected));
}

/// The question for a password is that of the last connect. A newer one that works
/// ends it: what is typed there would connect again.
#[tokio::test]
async fn a_newer_connect_ends_the_question_of_an_older_one() {
    let mut s = setup();
    s.lose(s.shop);
    s.connect(s.shop).await;
    assert!(s.asked().is_some());
    s.secrets.lost.lock().unwrap().clear();
    s.connect(s.shop).await;
    assert!(s.is_connected());
    assert_eq!(s.asked(), None);
}

#[tokio::test]
async fn a_disconnect_ends_the_question_for_a_password() {
    let mut s = setup();
    s.lose(s.shop);
    // The run waits as well, and what connects then does not run it after all.
    s.run(s.shop, UPDATE).await;
    assert!(s.asked().is_some());
    s.send(Message::Do(Action::Disconnect(s.shop))).await;
    assert_eq!(s.asked(), None);
    s.connect(s.shop).await;
    s.answer("typed").await;
    assert!(s.is_connected() && !s.sent(UPDATE));
}

/// What is typed would go to the other server, with the SQL that waits.
#[tokio::test]
async fn other_settings_end_the_question_for_a_password() {
    let mut s = setup();
    s.lose(s.shop);
    let tab = s.run(s.shop, UPDATE).await;
    s.edit(&[DialogMessage::Host("db2.example".into())]).await;
    s.save().await;
    assert_eq!(s.asked(), None);
    assert!(s.query_error(tab).is_some());
    s.connect(s.shop).await;
    s.answer("typed").await;
    assert!(s.is_connected() && !s.sent(UPDATE));
}

/// Something else that needs the connection waits for the password as well.
#[tokio::test]
async fn what_is_typed_as_a_password_stays_when_more_waits_for_it() {
    let mut s = setup();
    s.lose(s.shop);
    let tab = s.run(s.shop, UPDATE).await;
    s.send(Message::PromptInput("half".into())).await;
    s.send(Message::Do(Action::RefreshDatabases(s.shop))).await;
    let second = s.run(s.shop, "SELECT 2").await;
    assert_eq!(s.asked(), Some((s.shop, "half")));
    s.answer("typed").await;
    assert!(s.is_connected() && s.in_transaction(tab));
    assert!(s.sent("SELECT 2"));
    assert_eq!(s.query_error(second), None);
}

/// The question of another connection comes while the form is scrolled down.
#[tokio::test]
async fn the_name_is_in_view_after_the_password_question() {
    for answer in [Message::Escape, Message::PromptSubmit] {
        let s = setup();
        let blog = s.blog();
        s.lose(blog);
        let mut window = crate::window::Window::new(s.app, (800.0, 500.0));
        window
            .update(Message::Do(Action::NewConnection(DriverKind::MySql)))
            .await;
        window
            .update(Message::Dialog(DialogMessage::UseTls(true)))
            .await;
        let form = window.app.dialog.as_mut().expect("the form");
        form.test = TestState::Failed("No route to host. ".repeat(20));
        window.move_to(iced::Point::new(400.0, 200.0));
        let delta = iced::mouse::ScrollDelta::Pixels { x: 0.0, y: -500.0 };
        let wheel = iced::mouse::Event::WheelScrolled { delta };
        window.send(vec![iced::Event::Mouse(wheel)]);
        assert_eq!(window.visible("Name"), None, "scrolled out of view");
        window.update(Message::Do(Action::Connect(blog))).await;
        assert!(window.app.password_prompt.is_some());

        window.update(answer.clone()).await;
        assert!(window.app.password_prompt.is_none());
        let seen = window.focus_in_view.expect("a field with the focus");
        assert!(seen > 0.99, "{answer:?}: {seen}");
    }
}

const NOT_SAVED: &str = "Password not saved";
const NOT_REMOVED: &str = "The saved password could not be removed";
const DAMAGED: &str = "The file with the saved passwords is damaged";

impl Setup {
    /// The user denies, or allows, what macOS asks when a password is saved.
    fn refuse_saves(&self, refuse: bool) {
        let refused = SecretError::Other("The user denied access".into());
        *self.secrets.set_error.lock().unwrap() = refuse.then_some(refused);
    }

    fn damage_the_file(&self) {
        let damaged = SecretError::Other(DAMAGED.into());
        *self.secrets.delete_error.lock().unwrap() = Some(damaged);
    }

    /// Saves the form. The store answers when the returned task is settled.
    fn save_later(&mut self) -> Task<Message> {
        self.app.update(Message::Dialog(DialogMessage::Save))
    }

    fn told(&self, title: &str) -> bool {
        self.app.toasts.iter().any(|t| t.title == title)
    }

    /// Datadam starts again: only what is stored is left.
    fn restart(&mut self) {
        self.app = app_with(Ports {
            connector: self.connector.clone(),
            secrets: self.secrets.clone(),
            config: self.config.clone(),
            ..datadam_core::testing::ports()
        });
        self.app.motion.enabled = false;
    }
}

#[tokio::test]
async fn a_password_whose_save_was_refused_is_saved_by_the_next_save() {
    // Without a saved password so far, and with an older one.
    for older in [false, true] {
        let mut s = setup();
        if !older {
            s.secrets.passwords.lock().unwrap().remove(&s.shop);
        }
        s.refuse_saves(true);
        s.edit(&[DialogMessage::Password("typed".into())]).await;
        s.save().await;
        assert!(s.told(NOT_SAVED), "older: {older}");

        s.edit(&[]).await;
        assert!(!s.shows(SAVED), "older: {older}");
        s.refuse_saves(false);
        s.save().await;
        assert_eq!(s.password(), "typed");
        s.edit(&[]).await;
        assert!(s.shows(SAVED));

        // In a new run too, where nothing is left of the session.
        s.restart();
        s.connect(s.shop).await;
        assert_eq!(s.sent_passwords(), ["typed"]);
    }
}

#[tokio::test]
async fn an_older_save_does_not_hide_that_the_newer_one_failed() {
    let mut s = setup();
    s.edit(&[DialogMessage::Password("first".into())]).await;
    let first = s.save_later();
    s.edit(&[DialogMessage::Password("second".into())]).await;
    s.refuse_saves(true);
    s.save().await;
    assert!(s.told(NOT_SAVED));
    // The store gives way to the newer save, and calls that a success.
    s.refuse_saves(false);
    s.settle(first).await;
    s.edit(&[]).await;
    assert!(!s.shows(SAVED));
    s.save().await;
    assert_eq!(s.password(), "second");
}

#[tokio::test]
async fn two_connections_that_are_refused_together_are_both_told() {
    let mut s = setup();
    s.refuse_saves(true);
    let both = [s.shop, s.blog()];
    let mut saving = Vec::new();
    for conn in both {
        s.send(Message::Do(Action::EditConnection(conn))).await;
        let typed = DialogMessage::Password("typed".into());
        s.send(Message::Dialog(typed)).await;
        saving.push(s.save_later());
    }
    for answer in saving {
        s.settle(answer).await;
    }

    let told = s.app.toasts.iter().filter(|t| t.title == NOT_SAVED);
    assert_eq!(told.count(), 2);
    let log = s.app.log.iter().filter(|l| l.contains("not saved"));
    let log: Vec<&str> = log.map(String::as_str).collect();
    let line =
        |name| format!("Password for {name} not saved: Keychain error: The user denied access");
    assert_eq!(log, [line("Shop"), line("Blog")]);
    for conn in both {
        s.send(Message::Do(Action::EditConnection(conn))).await;
        assert!(s.app.dialog.is_some() && !s.shows(SAVED));
    }
}

#[tokio::test]
async fn a_failed_removal_says_that_the_password_was_not_removed() {
    // Saving is turned off, or the connection is deleted.
    for delete in [false, true] {
        let mut s = setup();
        s.damage_the_file();
        if delete {
            s.delete().await;
        } else {
            s.edit(&[DialogMessage::SavePassword(false)]).await;
            s.save().await;
        }
        assert!(s.told(NOT_REMOVED), "delete: {delete}");
        assert!(!s.told(NOT_SAVED));
        let log = s.app.log.iter().filter(|l| l.contains("assword"));
        let log: Vec<&str> = log.map(String::as_str).collect();
        let line =
            format!("The saved password of Shop could not be removed: Keychain error: {DAMAGED}");
        assert_eq!(log, [line.as_str()]);
        // Both texts are on screen, the title on one line.
        let window = crate::window::Window::new(s.app, (1280.0, 800.0));
        let title = window.bounds(NOT_REMOVED).expect("the title");
        let body = window.bounds(&format!("Shop: Keychain error: {DAMAGED}"));
        let body = body.expect("the body");
        assert!(title.height < 25.0, "{title:?}");
        assert!(body.y >= title.y + title.height && body.height < 40.0);
        assert!(body.x + body.width <= 1280.0 && body.y + body.height <= 800.0);
    }
}

#[tokio::test]
async fn a_password_that_could_not_be_removed_is_still_saved() {
    let mut s = setup();
    s.damage_the_file();
    for save in [false, true] {
        s.edit(&[DialogMessage::SavePassword(save)]).await;
        s.save().await;
    }
    s.edit(&[]).await;
    assert!(s.shows(SAVED));
}

#[tokio::test]
async fn a_failed_save_that_no_longer_matters_says_nothing() {
    for delete in [false, true] {
        let mut s = setup();
        s.refuse_saves(true);
        s.edit(&[DialogMessage::Password("typed".into())]).await;
        let saving = s.save_later();
        if delete {
            s.delete().await;
        } else {
            s.edit(&[DialogMessage::SavePassword(false)]).await;
            s.save().await;
        }
        let said = (s.app.log.len(), s.app.toasts.len());
        s.settle(saving).await;
        assert_eq!((s.app.log.len(), s.app.toasts.len()), said, "{delete}");
        assert!(!s.told(NOT_SAVED) && !s.told(NOT_REMOVED));
    }
}

const NOTHING_SAVED: &str = "There is no saved password for this connection";

impl Setup {
    /// Shop is a connection for which nothing was ever saved.
    fn nothing_saved() -> Self {
        let s = setup();
        s.secrets.passwords.lock().unwrap().remove(&s.shop);
        s
    }

    fn remembered(&self) -> Option<String> {
        let passwords = self.secrets.passwords.lock().unwrap();
        passwords.get(&self.shop).cloned()
    }

    fn test_error(&self) -> Option<&str> {
        match &self.app.dialog.as_ref().expect("the form").test {
            TestState::Failed(error) => Some(error),
            _ => None,
        }
    }
}

#[tokio::test]
async fn a_password_that_is_not_found_is_asked_for() {
    let mut s = Setup::nothing_saved();
    s.edit(&[]).await;
    assert!(s.shows(SAVED), "nobody looked yet");
    s.send(Message::Escape).await;
    let tab = s.run(s.shop, "SELECT 1").await;
    assert_eq!(s.asked(), Some((s.shop, "")));
    assert!(s.shows(&format!(
        "{NOTHING_SAVED}. The password is kept for this session only."
    )));
    assert_eq!(s.sent_passwords(), [""; 0]);

    s.answer("typed").await;
    assert!(s.is_connected() && s.sent("SELECT 1"));
    assert_eq!(s.query_error(tab), None);
    assert_eq!(s.remembered(), None, "for this session only");
    // Save stores it, as after a loss.
    s.edit(&[]).await;
    assert!(!s.shows(SAVED));
    s.save().await;
    assert_eq!(s.password(), "typed");
}

#[tokio::test]
async fn an_account_without_a_password_is_asked_once() {
    for lost in [false, true] {
        let mut s = Setup::nothing_saved();
        if lost {
            s.lose(s.shop);
        }
        s.connect(s.shop).await;
        s.answer("").await;
        assert!(s.is_connected());
        assert_eq!(s.remembered().as_deref(), Some(""), "lost: {lost}");

        s.restart();
        s.connect(s.shop).await;
        assert_eq!(s.asked(), None);
        assert!(s.is_connected());
        assert_eq!(s.sent_passwords(), ["", ""]);
        // Test uses it too.
        s.edit(&[DialogMessage::Test]).await;
        assert_eq!(s.test_error(), None);
        assert_eq!(s.sent_passwords(), [""; 3]);
    }
}

#[tokio::test]
async fn an_empty_answer_is_not_remembered_when_the_connection_fails() {
    let mut s = Setup::nothing_saved();
    s.connector = Arc::new(FakeConnector::refusing());
    s.restart();
    s.connect(s.shop).await;
    s.answer("").await;
    assert!(matches!(s.status(s.shop), ConnStatus::Failed(_)));
    assert_eq!(s.remembered(), None);
    s.connect(s.shop).await;
    assert_eq!(s.asked(), Some((s.shop, "")));
}

#[tokio::test]
async fn an_empty_answer_is_not_remembered_when_saving_is_off() {
    let mut s = Setup::nothing_saved();
    s.do_not_save(s.shop);
    s.connect(s.shop).await;
    s.answer("").await;
    assert!(s.is_connected());
    assert_eq!(s.remembered(), None);

    // Also when it was turned off while it was connecting.
    let mut s = Setup::nothing_saved();
    s.connect(s.shop).await;
    let connecting = s.app.update(Message::PromptSubmit);
    s.edit(&[DialogMessage::SavePassword(false)]).await;
    s.save().await;
    s.settle(connecting).await;
    assert!(s.is_connected());
    assert_eq!(s.remembered(), None);
}

#[tokio::test]
async fn no_password_is_forgotten_with_the_setting_and_the_connection() {
    for delete in [false, true] {
        let mut s = Setup::nothing_saved();
        s.connect(s.shop).await;
        s.answer("").await;
        assert_eq!(s.remembered().as_deref(), Some(""));
        if delete {
            s.delete().await;
            assert_eq!(s.remembered(), None);
            continue;
        }
        for save in [false, true] {
            s.edit(&[DialogMessage::SavePassword(save)]).await;
            s.save().await;
            assert_eq!(s.remembered(), None);
        }
        s.restart();
        s.connect(s.shop).await;
        assert_eq!(s.asked(), Some((s.shop, "")));
    }
}

#[tokio::test]
async fn testing_without_a_password_says_that_there_is_none() {
    let none = format!("{NOTHING_SAVED}; type the password to test");
    let mut s = Setup::nothing_saved();
    s.edit(&[DialogMessage::Test]).await;
    assert_eq!(s.test_error(), Some(none.as_str()));

    // Saving is turned on in the form, but not saved yet.
    let mut off = s.saved();
    off.save_password = false;
    s.app.config.upsert(off);
    s.edit(&[DialogMessage::SavePassword(true), DialogMessage::Test])
        .await;
    assert_eq!(s.test_error(), Some(none.as_str()));
    assert_eq!(s.sent_passwords(), [""; 0]);

    let typed = DialogMessage::Password("typed".into());
    s.edit(&[typed, DialogMessage::Test]).await;
    assert_eq!(s.test_error(), None);
    assert_eq!(s.sent_passwords(), ["typed"]);
}

#[tokio::test]
async fn a_new_connection_with_an_empty_field_is_asked_once() {
    let mut s = setup();
    let new = Action::NewConnection(DriverKind::MariaDb);
    s.send(Message::Do(new)).await;
    // Before it is saved, a test takes the form as it is.
    s.send(Message::Dialog(DialogMessage::Test)).await;
    assert_eq!(s.test_error(), None);
    assert_eq!(s.sent_passwords(), [""]);
    s.shop = s.app.dialog.as_ref().unwrap().cfg.id;
    s.save().await;

    s.connect(s.shop).await;
    assert_eq!(s.asked(), Some((s.shop, "")));
    s.answer("").await;
    s.restart();
    s.connect(s.shop).await;
    assert_eq!(s.asked(), None);
    assert!(s.is_connected());
}

impl Setup {
    /// What reading a password fails with from now on.
    fn reading_fails(&self, error: Option<SecretError>) {
        *self.secrets.get_error.lock().unwrap() = error;
    }
}

fn refused() -> SecretError {
    SecretError::Other("The user denied access".into())
}

/// Nobody knows then what is stored, so it has to stay.
#[tokio::test]
async fn an_empty_answer_after_a_refusal_keeps_the_saved_password() {
    let locked = SecretError::Unavailable("locked".into());
    for error in [refused(), locked] {
        let mut s = setup();
        s.reading_fails(Some(error));
        s.connect(s.shop).await;
        s.answer("").await;
        assert!(s.is_connected());
        assert_eq!(s.password(), "secret");
        s.edit(&[]).await;
        assert!(s.shows(SAVED));

        s.reading_fails(None);
        s.restart();
        s.connect(s.shop).await;
        assert_eq!(s.asked(), None);
        assert_eq!(s.sent_passwords(), ["", "secret"]);
    }
}

/// The last reason counts: it says most about what is stored now.
#[tokio::test]
async fn a_question_that_is_asked_again_has_the_reason_of_the_last_time() {
    // Nothing was found, and then macOS refuses. Another Datadam may have
    // saved a password in between.
    let mut s = Setup::nothing_saved();
    s.connect(s.shop).await;
    let saved = (s.shop, "secret".to_string());
    s.secrets.passwords.lock().unwrap().extend([saved]);
    s.reading_fails(Some(refused()));
    s.connect(s.shop).await;
    s.answer("").await;
    assert!(s.is_connected());
    assert_eq!(s.password(), "secret");

    // The other way around there is certainly nothing.
    let mut s = Setup::nothing_saved();
    s.reading_fails(Some(refused()));
    s.connect(s.shop).await;
    s.reading_fails(None);
    s.connect(s.shop).await;
    s.answer("").await;
    assert_eq!(s.remembered().as_deref(), Some(""));
}

/// Without "Save password" nobody looked whether there is one.
#[tokio::test]
async fn turning_saving_on_while_connecting_remembers_no_empty_answer() {
    let mut s = setup();
    s.do_not_save(s.shop);
    s.connect(s.shop).await;
    let connecting = s.app.update(Message::PromptSubmit);
    s.edit(&[DialogMessage::SavePassword(true)]).await;
    s.save().await;
    s.settle(connecting).await;
    assert!(s.is_connected());
    assert_eq!(s.password(), "secret");
}

const OLD_ROWS: &str = "Loaded before the settings of Shop changed; refresh first";

/// A table with the columns `id` and `code`, of which one is the key.
fn structure(key: &str) -> TableStructure {
    let column = |name: &str| ColumnInfo {
        name: name.into(),
        column_type: "int".into(),
        nullable: false,
        key: if name == key {
            "PRI".into()
        } else {
            String::new()
        },
        default: None,
        extra: String::new(),
        comment: String::new(),
    };
    TableStructure {
        columns: vec![column("id"), column("code")],
        indexes: vec![IndexInfo {
            name: "PRIMARY".into(),
            columns: vec![key.into()],
            unique: true,
            primary: true,
            index_type: "BTREE".into(),
        }],
        ddl: String::new(),
    }
}

/// The row `id = 12, code = 7`.
fn one_row() -> ResultSet {
    let column = |name: &str| column_meta(name, "int");
    ResultSet {
        columns: vec![column("id"), column("code")],
        rows: vec![vec![Cell::Text("12".into()), Cell::Text("7".into())]].into(),
        ..ResultSet::default()
    }
}

fn rows_answer(tab: u64, result: Result<Vec<ResultSet>, String>) -> Message {
    query_done(tab, "", result.map_err(Into::into))
}

/// Shop is on `test.example.com`, with the rows of a table in view.
async fn setup_with_rows() -> (Setup, u64) {
    let mut database = FakeDatabase::default();
    database.result = one_row();
    *database.structure.lock().unwrap() = structure("id");
    let mut s = setup_on(database);
    s.edit(&[to_host("test.example.com")]).await;
    s.save().await;
    let tab = s.open_rows(s.shop).await;
    assert!(s.rows_can_change(tab).await);
    (s, tab)
}

fn to_host(host: &str) -> DialogMessage {
    DialogMessage::Host(host.into())
}

impl Setup {
    async fn open_rows(&mut self, conn: ConnId) -> u64 {
        let open = Action::OpenData {
            conn,
            database: "shop".into(),
            table: "orders".into(),
        };
        self.send(Message::Do(open)).await;
        self.app.active_tab.unwrap()
    }

    async fn move_to_production(&mut self) {
        self.edit(&[to_host("production.example.com")]).await;
        self.save().await;
    }

    /// Whether the row of this tab can be added to, edited, duplicated and
    /// deleted: all of them, or none.
    async fn rows_can_change(&mut self, tab: u64) -> bool {
        assert!(self.app.row_editor.is_none() && self.app.confirm_delete.is_none());
        let mut can = Vec::new();
        for action in [
            Action::AddRow(tab),
            Action::EditRow(tab, 0),
            Action::DuplicateRow(tab, 0),
            Action::DeleteRow(tab, 0),
        ] {
            self.send(Message::Do(action)).await;
            let editor = self.app.row_editor.take().is_some();
            can.push(editor || self.app.confirm_delete.take().is_some());
        }
        let cell = Menu::Cell {
            tab,
            row: 0,
            col: 0,
        };
        self.send(Message::ShowMenu(cell)).await;
        for entry in ["Edit row…", "Duplicate row…", "Delete row"] {
            can.push(self.shows(entry));
        }
        assert!(self.shows("Copy value"));
        self.send(Message::Escape).await;
        can.push(self.shows("+ Add row"));
        assert!(can.iter().all(|c| *c == can[0]), "{can:?}");
        can[0]
    }

    fn reason(&self, tab: u64) -> String {
        self.app.rows_editable(tab).expect_err("a reason")
    }

    fn rows(&self, tab: u64) -> usize {
        let query = &self.app.data_tab(tab).unwrap().query;
        query.selected_result().map_or(0, |r| r.rows.len())
    }

    async fn refresh(&mut self, tab: u64) {
        self.send(Message::Do(Action::ReloadData(tab))).await;
    }
}

/// The rows of one server must not lead to a change on another.
#[tokio::test]
async fn rows_from_before_other_settings_cannot_be_changed() {
    let (mut s, tab) = setup_with_rows().await;
    s.move_to_production().await;
    for connected in [false, true] {
        if connected {
            s.connect(s.shop).await;
        }
        assert_eq!(s.is_connected(), connected);
        assert!(!s.rows_can_change(tab).await);
        assert!(s.shows(OLD_ROWS));
        // They are still there to read.
        assert_eq!(s.rows(tab), 1);
        assert!(s.shows("12"));
    }

    s.refresh(tab).await;
    assert!(s.rows_can_change(tab).await);
    assert!(!s.shows(OLD_ROWS));
    let connects = s.connector.connects.lock().unwrap();
    assert_eq!(connects.last().unwrap().host, "production.example.com");
}

#[tokio::test]
async fn every_change_that_needs_a_new_session_counts_and_no_other() {
    for (change, blocks) in [
        (DialogMessage::Password("changed".into()), true),
        (DialogMessage::Port("3307".into()), true),
        (DialogMessage::Name("Shop".into()), false),
        (DialogMessage::Mode(ConnectionMode::Cautious), false),
    ] {
        for connected in [true, false] {
            let (mut s, tab) = setup_with_rows().await;
            if !connected {
                s.send(Message::Do(Action::Disconnect(s.shop))).await;
            }
            s.edit(std::slice::from_ref(&change)).await;
            s.save().await;
            assert_eq!(s.rows_can_change(tab).await, !blocks, "{change:?}");
        }
    }
    // Back to what it was is a change too: nobody looked at what is there now.
    let (mut s, tab) = setup_with_rows().await;
    s.move_to_production().await;
    s.edit(&[to_host("test.example.com")]).await;
    s.save().await;
    assert_eq!(s.reason(tab), OLD_ROWS);
}

#[tokio::test]
async fn rows_of_other_connections_and_new_tabs_can_be_changed() {
    let (mut s, tab) = setup_with_rows().await;
    let elsewhere = s.open_rows(s.blog()).await;
    s.move_to_production().await;
    assert!(s.rows_can_change(elsewhere).await);
    s.send(Message::Do(Action::CloseTab(tab))).await;
    let fresh = s.open_rows(s.shop).await;
    assert!(s.rows_can_change(fresh).await);
}

/// The table can have another key on the other server.
#[tokio::test]
async fn a_refresh_after_other_settings_reads_the_key_again() {
    let (mut s, tab) = setup_with_rows().await;
    s.move_to_production().await;
    *s.database.structure.lock().unwrap() = structure("code");
    s.refresh(tab).await;
    s.send(Message::Do(Action::DeleteRow(tab, 0))).await;
    let (_, key, _) = s.app.confirm_delete.as_ref().expect("the question");
    assert_eq!(key.label(), "code = 7");
}

fn typed(tab: u64, text: &str) -> Message {
    Message::Clause {
        tab,
        clause: Clause::Where,
        edit: ClauseEdit::Do(paste(text)),
    }
}

/// What the user is still typing is for later.
#[tokio::test]
async fn a_load_that_waits_uses_what_was_asked_for() {
    let (mut s, tab) = setup_with_rows().await;
    let all = "SELECT * FROM shop.orders";
    let asked = |s: &Setup| std::mem::take(&mut *s.database.executed.lock().unwrap());
    asked(&s);
    s.send(typed(tab, "id > 1")).await;
    // Two clicks on a header, and the first one is not answered yet.
    let first = s.app.update(Message::SortColumn(tab, 0));
    s.send(Message::SortColumn(tab, 0)).await;
    s.send(typed(tab, " AND id = ")).await;
    s.settle(first).await;
    let sorted = |by: &str| format!("{all} WHERE id > 1 ORDER BY `id` {by} LIMIT 200");
    assert_eq!(asked(&s), [sorted("ASC"), sorted("DESC")]);
    let d = s.app.data_tab(tab).unwrap();
    assert!(!d.query.running && d.query.error.is_none());
    assert_eq!(d.filter.text(), "id > 1 AND id = ");

    // The same for the rows that are loaded again after one was deleted.
    s.send(Message::Do(Action::DeleteRow(tab, 0))).await;
    s.send(Message::ConfirmDelete).await;
    assert_eq!(asked(&s), [sorted("DESC")]);
    s.refresh(tab).await;
    let typed = "SELECT * FROM shop.orders WHERE id > 1 AND id =  ORDER BY `id` DESC LIMIT 200";
    assert_eq!(asked(&s), [typed]);
}

/// Neither the export itself, nor what is loaded after it.
#[tokio::test]
async fn an_export_of_a_table_leaves_what_is_half_typed() {
    let (mut s, tab) = setup_with_rows().await;
    let asked = |s: &Setup| {
        let mut asked = std::mem::take(&mut *s.database.executed.lock().unwrap());
        asked.retain(|sql| sql != "CLOSE");
        asked
    };
    let filter = |s: &Setup| s.app.data_tab(tab).unwrap().filter.text().to_string();
    s.send(typed(tab, "id > 1")).await;
    s.send(Message::Limit(tab, "1".into())).await;
    s.refresh(tab).await;
    asked(&s);
    let all = "SELECT * FROM shop.orders WHERE id > 1";
    s.send(typed(tab, " AND id = ")).await;
    s.send(Message::CopyResult(tab)).await;
    assert_eq!(asked(&s), [format!("again: {all}")]);
    assert_eq!(s.app.toasts.last().unwrap().title, "Copied to clipboard");
    assert_eq!(filter(&s), "id > 1 AND id = ");

    // A click during the export runs after it, with the fields of that moment.
    s.send(Message::Clause {
        tab,
        clause: Clause::Where,
        edit: ClauseEdit::Do(iced::widget::text_editor::Action::SelectAll),
    })
    .await;
    s.send(typed(tab, "id > 1")).await;
    let export = s.app.update(Message::CopyResult(tab));
    s.send(Message::SortColumn(tab, 0)).await;
    s.send(typed(tab, " AND id = ")).await;
    s.settle(export).await;
    let after = format!("{all} ORDER BY `id` ASC LIMIT 1");
    assert_eq!(asked(&s), [format!("again: {all}"), after]);
    assert_eq!(filter(&s), "id > 1 AND id = ");
}

/// Without rows it is the structure alone that can be from another server.
#[tokio::test]
async fn a_refresh_reads_the_key_again_when_there_are_no_rows() {
    let (mut s, tab) = setup_with_rows().await;
    s.send(rows_answer(tab, Err("no such column".into()))).await;
    assert_eq!(s.rows(tab), 0);
    s.move_to_production().await;
    assert_eq!(s.reason(tab), OLD_ROWS);
    *s.database.structure.lock().unwrap() = structure("code");
    s.refresh(tab).await;
    s.send(Message::Do(Action::DeleteRow(tab, 0))).await;
    let (_, key, _) = s.app.confirm_delete.as_ref().expect("the question");
    assert_eq!(key.label(), "code = 7");
}

#[tokio::test]
async fn a_refresh_reads_a_structure_that_failed_again() {
    let (mut s, tab) = setup_with_rows().await;
    let failed = Response::Structure(tab, Err("timed out".into()));
    s.send(Message::Worker(failed)).await;
    assert!(s.reason(tab).contains("timed out"));
    s.refresh(tab).await;
    assert!(s.rows_can_change(tab).await);
}

#[tokio::test]
async fn an_answer_from_before_other_settings_does_not_count() {
    let (mut s, tab) = setup_with_rows().await;
    // The server has not answered yet.
    let _loading = s.app.update(Message::Do(Action::ReloadData(tab)));
    s.move_to_production().await;
    s.send(rows_answer(tab, Ok(vec![one_row()]))).await;
    assert_eq!((s.rows(tab), s.reason(tab)), (1, OLD_ROWS.into()));
    s.refresh(tab).await;
    assert!(s.rows_can_change(tab).await);
}

/// The structure is asked for when the tab opens, and can take longer than
/// the rows.
#[tokio::test]
async fn a_structure_from_before_other_settings_does_not_count() {
    let (mut s, first) = setup_with_rows().await;
    s.send(Message::Do(Action::CloseTab(first))).await;
    let open = Action::OpenData {
        conn: s.shop,
        database: "shop".into(),
        table: "orders".into(),
    };
    let asked = s.app.update(Message::Do(open));
    let tab = s.app.active_tab.unwrap();
    // What the first server answers, held up on the way back.
    let mut answers = Vec::new();
    let mut actions = task::into_stream(asked).unwrap();
    while let Some(action) = actions.next().await {
        if let RuntimeAction::Output(message) = action {
            answers.push(message);
        }
    }
    let (rows, structures): (Vec<_>, Vec<_>) = answers.into_iter().partition(|m| {
        matches!(
            m,
            Message::Answered {
                response: Response::QueryDone { .. },
                ..
            }
        )
    });
    assert_eq!(structures.len(), 1);
    for message in rows {
        s.send(message).await;
    }

    s.move_to_production().await;
    *s.database.structure.lock().unwrap() = structure("code");
    s.refresh(tab).await;
    for message in structures {
        s.send(message).await;
    }
    s.send(Message::Do(Action::DeleteRow(tab, 0))).await;
    let (_, key, _) = s.app.confirm_delete.as_ref().expect("the question");
    assert_eq!(key.label(), "code = 7");
}

#[tokio::test]
async fn a_refresh_that_fails_leaves_the_rows_as_they_were() {
    let (mut s, tab) = setup_with_rows().await;
    s.move_to_production().await;
    s.lose(s.shop);
    s.refresh(tab).await;
    s.send(Message::PromptCancel).await;
    assert_eq!((s.rows(tab), s.reason(tab)), (1, OLD_ROWS.into()));
    s.refresh(tab).await;
    s.answer("typed").await;
    assert!(s.rows_can_change(tab).await);
}

// Saving the connections

#[tokio::test]
async fn saving_a_connection_does_not_write_in_update() {
    let mut s = setup();
    s.edit(&[DialogMessage::Name("Shop 2".into())]).await;
    *s.config.saved.lock().unwrap() = AppConfig::default();
    let task = s.app.update(Message::Dialog(DialogMessage::Save));
    assert!(s.config.saved.lock().unwrap().connections.is_empty());
    s.settle(task).await;
    assert_eq!(s.saved().name, "Shop 2");
}

/// Connections that can't be written.
struct Unwritable;

impl ConfigStore for Unwritable {
    fn load(&self) -> AppConfig {
        AppConfig::default()
    }

    fn save(&self, _: &AppConfig) -> Result<(), ConfigError> {
        Err(ConfigError::Write("disk full".into()))
    }

    fn location(&self) -> Option<String> {
        None
    }
}

#[tokio::test]
async fn a_failed_save_shows_a_toast() {
    let mut s = setup();
    s.app = app_with(Ports {
        config: Arc::new(Unwritable),
        ..datadam_core::testing::ports()
    });
    s.app.motion.enabled = false;
    s.send(Message::Do(Action::NewConnection(DriverKind::MariaDb)))
        .await;
    s.send(Message::Dialog(DialogMessage::Host("db.example".into())))
        .await;
    s.save().await;
    let toast = s.app.toasts.last().unwrap();
    assert_eq!(toast.title, "Connections not saved");
    assert_eq!(toast.body, "disk full");
    assert_eq!(s.app.log.last().unwrap(), "Saving failed: disk full");
    // It does not stop the quitting.
    let task = s.app.update(Message::CloseRequested);
    let mut actions = task::into_stream(task).expect("quitting");
    assert!(matches!(
        actions.next().await,
        Some(RuntimeAction::Output(Message::Exit))
    ));
}

#[tokio::test]
async fn a_save_that_fails_while_quitting_waits_does_not_stop_it() {
    let mut s = setup();
    s.app = app_with(Ports {
        config: Arc::new(Unwritable),
        ..datadam_core::testing::ports()
    });
    s.app.motion.enabled = false;
    s.send(Message::Do(Action::NewConnection(DriverKind::MariaDb)))
        .await;
    s.send(Message::Dialog(DialogMessage::Host("db.example".into())))
        .await;
    let save = s.app.update(Message::Dialog(DialogMessage::Save));
    let quit = s.app.update(Message::CloseRequested);
    if let Some(mut actions) = task::into_stream(quit) {
        assert!(actions.next().await.is_none(), "not saved yet");
    }

    let mut actions = task::into_stream(save).expect("the save");
    let Some(RuntimeAction::Output(failed)) = actions.next().await else {
        panic!("no answer to the save");
    };
    let quit = s.app.update(failed);
    assert_eq!(s.app.toasts.last().unwrap().title, "Connections not saved");
    let mut actions = task::into_stream(quit).expect("quitting goes on");
    assert!(matches!(
        actions.next().await,
        Some(RuntimeAction::Output(Message::Exit))
    ));
}

fn pasted(url: &str) -> DialogMessage {
    Paste::Form.answer(Some(url.into()))
}

/// The saved password of Shop is for `root@localhost`.
#[tokio::test]
async fn the_password_of_a_connection_does_not_go_to_the_server_of_a_url() {
    // Also when it can't be taken out of the keychain, and when the one of this
    // session is known too.
    for (damaged, session) in [(false, false), (true, false), (false, true), (true, true)] {
        let case = format!("damaged: {damaged}, session: {session}");
        let mut s = setup();
        if damaged {
            s.damage_the_file();
        }
        if session {
            let mut cfg = s.app.config.get(s.shop).unwrap().clone();
            cfg.password = "secret".into();
            s.app.config.upsert(cfg);
        }
        let url = pasted("mariadb://root@prod.example.com/shop");
        s.edit(&[url, DialogMessage::Test]).await;
        assert_eq!(s.sent_passwords(), [""; 0], "{case}");
        s.save().await;
        assert!(s.app.dialog.is_none(), "{case}");
        assert_eq!(s.saved().host, "prod.example.com", "{case}");
        assert_eq!(s.saved().mode, ConnectionMode::Cautious, "{case}");
        assert_eq!(s.has_password(), damaged, "{case}");

        s.connect(s.shop).await;
        assert_eq!(s.asked().map(|(conn, _)| conn), Some(s.shop), "{case}");
        assert_eq!(s.sent_passwords(), [""; 0], "{case}");
        s.answer("new").await;
        assert_eq!(s.sent_passwords(), ["new"], "{case}");
    }
}

#[tokio::test]
async fn a_url_for_the_same_server_and_user_keeps_the_saved_password() {
    let mut s = setup();
    s.edit(&[pasted("mysql://root@localhost/stock")]).await;
    s.save().await;
    assert_eq!(s.saved().database.as_deref(), Some("stock"));
    assert!(s.saved().save_password);
    s.connect(s.shop).await;
    assert_eq!(s.sent_passwords(), ["secret"]);
}

#[tokio::test]
async fn the_password_in_a_url_replaces_the_saved_one() {
    for (written, password) in [("n%40w", "n@w"), ("", "")] {
        let mut s = setup();
        let url = format!("mariadb://root:{written}@prod.example.com/shop");
        s.edit(&[pasted(&url)]).await;
        s.save().await;
        assert_eq!(s.password(), password);
        s.connect(s.shop).await;
        assert_eq!(s.asked(), None);
        assert_eq!(s.sent_passwords(), [password]);
        let told = s.app.log.iter().any(|line| line.contains("n@w"));
        assert!(!told, "a password in the log");
    }
}

/// The answer to a test from before a URL is not that to the one after it.
#[tokio::test]
async fn an_older_test_does_not_answer_for_the_newer_one() {
    let mut s = setup();
    s.edit(&[]).await;
    let test = |s: &mut Setup| {
        let _ = s.app.update(Message::Dialog(DialogMessage::Test));
        s.app.dialog.as_ref().unwrap().test_number
    };
    let answer = |number, error: &str| Message::TestAnswered {
        number,
        response: Response::TestResult(Err(error.into())),
    };
    let first = test(&mut s);
    let url = pasted("mariadb://root:x@prod.example.com/shop");
    s.send(Message::Dialog(url)).await;
    let second = test(&mut s);
    s.send(answer(first, "the first")).await;
    let state = |s: &Setup| match &s.app.dialog.as_ref().unwrap().test {
        TestState::Running => "running".to_string(),
        TestState::Failed(error) => error.clone(),
        _ => panic!("another state"),
    };
    assert_eq!(state(&s), "running");
    s.send(answer(second, "the second")).await;
    assert_eq!(state(&s), "the second");
}
