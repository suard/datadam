//! Deleting a connection and saving an edited one: both ask first when that
//! would roll back an open transaction. The worker does what the app asks, on
//! a fake server.

use std::sync::Arc;

use datadam::app::{Action, App, Message, PendingDiscard, TabKind};
use datadam::ui::connection_dialog::DialogMessage;
use datadam_core::domain::{ConnId, ConnectionConfig, ConnectionMode, DriverKind};
use datadam_core::ports::Ports;
use datadam_core::testing::{FakeConnector, FakeDatabase, MemoryConfig, MemorySecrets};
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
    let database = Arc::new(FakeDatabase::default());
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
    let mut app = App::new(Ports {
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
        let task = self.app.update(message);
        self.settle(task).await;
    }

    async fn settle(&mut self, task: Task<Message>) {
        let mut tasks = vec![task];
        while let Some(task) = tasks.pop() {
            let Some(mut actions) = task::into_stream(task) else {
                continue;
            };
            while let Some(action) = actions.next().await {
                if let RuntimeAction::Output(message) = action {
                    tasks.push(self.app.update(message));
                }
            }
        }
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
    assert!(s.shows("SQL: Shop · 1 statement"));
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
    let paste = iced::widget::text_editor::Edit::Paste(Arc::new(format!("; {UPDATE}")));
    let paste = iced::widget::text_editor::Action::Edit(paste);
    s.send(Message::Editor(tab, paste)).await;
    // The server has not answered yet.
    let _running = s.app.update(Message::Run { tab, script: true });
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
    assert!(s.shows("SQL: Shop · 1 statement"));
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
    let run = s.app.update(Message::Run { tab, script: true });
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
        let error = query.error.as_deref().expect("says why");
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

/// Disconnect does not stop a connect, so its answer can come during the next.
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
