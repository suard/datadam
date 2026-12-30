//! Quitting, however it is asked: with the close button, by macOS (Cmd+Q, the
//! menu bar, the Dock), or because the user logs out. How macOS asks is in
//! `platform.rs`; here it only is a message.

use std::sync::{Arc, Mutex};

use datadam::app::{Action, App, Menu, Message, PendingDiscard, TabKind};
use datadam::platform::Logout;
use datadam::worker::Response;
use datadam_core::domain::{ConnectionConfig, DriverKind, ServerInfo};
use datadam_core::ports::Ports;
use datadam_core::testing::{FakeInstaller, FakeReleases, InstallerCall, MemorySettings};
use iced::Task;
use iced_test::futures::futures::StreamExt;
use iced_test::runtime::{Action as RuntimeAction, task};

mod window;
use window::app_with;

/// Of a window of 1280 by 800: where the question is.
const MIDDLE: iced::Point = iced::Point::new(640.0, 400.0);

/// An app, with what macOS was told about logging out.
struct Setup {
    app: App,
    tab: u64,
    installer: Arc<FakeInstaller>,
    answers: Arc<Mutex<Vec<bool>>>,
}

/// A connected app with a SQL tab.
fn setup() -> Setup {
    let installer = Arc::new(FakeInstaller::default());
    let settings = Arc::new(MemorySettings::default());
    settings.saved.lock().unwrap().auto_update = true;
    let mut app = app_with(Ports {
        releases: Arc::new(FakeReleases::default()),
        installer: installer.clone(),
        settings,
        ..datadam_core::testing::ports()
    });
    app.motion.enabled = false;
    let connection = ConnectionConfig::new(DriverKind::MariaDb);
    let conn = connection.id;
    app.config.upsert(connection);
    let info = ServerInfo {
        version: "11.4.5-MariaDB".into(),
        flavor: DriverKind::MariaDb,
    };
    let _ = app.update(Message::Worker(Response::Connected(conn, Ok(info))));
    let _ = app.update(Message::Do(Action::OpenSql {
        conn,
        database: None,
        sql: "UPDATE t SET a = 1".into(),
    }));
    let tab = app.active_tab.unwrap();
    Setup {
        app,
        tab,
        installer,
        answers: Arc::default(),
    }
}

fn setup_with_transaction() -> Setup {
    let mut s = setup();
    let _ = s.app.update(Message::ToggleCommitMode(s.tab));
    let tab = s.tab;
    let _ = s.app.update(Message::Run { tab, script: true });
    let _ = s.app.update(Message::Worker(Response::QueryDone {
        tab,
        sql: "UPDATE t SET a = 1".into(),
        result: Ok(vec![]),
        lost_session: false,
        in_transaction: Some(true),
        session_database: None,
        goes_on: true,
    }));
    assert!(s.in_transaction());
    s
}

impl Setup {
    fn in_transaction(&self) -> bool {
        let tab = self.app.tab(self.tab).unwrap();
        matches!(&tab.kind, TabKind::Sql(s) if s.tx.open)
    }

    fn asks(&self) -> bool {
        self.app.confirm_discard == Some(PendingDiscard::Quit)
    }

    /// The user logs out: macOS waits for an answer.
    fn logout(&self) -> Message {
        let answers = self.answers.clone();
        let logout = Logout::new(move |go_on| answers.lock().unwrap().push(go_on));
        Message::QuitRequested(Some(logout))
    }

    fn answers(&self) -> Vec<bool> {
        self.answers.lock().unwrap().clone()
    }

    /// Returns whether the app quit by itself.
    async fn send(&mut self, message: Message) -> bool {
        let task = self.app.update(message);
        self.settle(task).await
    }

    async fn settle(&mut self, task: Task<Message>) -> bool {
        let mut quit = false;
        let mut tasks = vec![task];
        while let Some(task) = tasks.pop() {
            let Some(mut actions) = task::into_stream(task) else {
                continue;
            };
            while let Some(action) = actions.next().await {
                match action {
                    RuntimeAction::Output(message) => tasks.push(self.app.update(message)),
                    RuntimeAction::Exit => quit = true,
                    _ => {}
                }
            }
        }
        quit
    }

    fn click(&mut self, label: &str) -> Vec<Message> {
        let settings = datadam::ui::style::settings();
        let view = self.app.view();
        let mut ui = iced_test::Simulator::with_size(settings, (1280.0, 800.0), view);
        ui.click(label).unwrap_or_else(|e| panic!("{label}: {e}"));
        ui.into_messages().collect()
    }

    fn installs(&self) -> usize {
        let calls = self.installer.calls.lock().unwrap();
        calls
            .iter()
            .filter(|call| **call == InstallerCall::Install)
            .count()
    }

    /// Makes a new version wait for the quit.
    async fn stage(&mut self) {
        use datadam::app::updates::UpdateMessage;
        use datadam_core::usecase::update::State;
        let new = "99.0.0".parse().unwrap();
        *self.installer.staged.lock().unwrap() = Some(new);
        let release = datadam_core::domain::Release {
            version: new,
            platform: "macos-arm64".into(),
            file: "Datadam.zip".into(),
            size: 1000,
            sha256: "0".repeat(64),
            notes: "Faster".into(),
        };
        let found = Message::Worker(Response::UpdateChecked(Ok(release)));
        let _ = self.app.update(Message::Update(UpdateMessage::CheckNow));
        self.send(found).await;
        let state = self.app.updates.updater.state();
        assert!(matches!(state, State::Staged(_)), "{state:?}");
    }
}

#[tokio::test]
async fn cmd_q_asks_about_an_open_transaction() {
    let mut s = setup_with_transaction();
    assert!(!s.send(Message::QuitRequested(None)).await);
    assert!(s.asks());
    for message in s.click("Cancel") {
        assert!(!s.send(message).await);
    }
    assert!(!s.asks());
    assert!(s.in_transaction());

    assert!(!s.send(Message::QuitRequested(None)).await);
    assert!(s.send(Message::ConfirmDiscard).await);
}

#[tokio::test]
async fn cmd_q_without_a_transaction_installs_what_waits_and_quits() {
    let mut s = setup();
    s.stage().await;
    assert!(s.send(Message::QuitRequested(None)).await);
    assert_eq!(s.installs(), 1);
}

#[tokio::test]
async fn cancelling_the_question_cancels_the_logout() {
    for cancel in [Message::CancelDiscard, Message::Escape] {
        let mut s = setup_with_transaction();
        assert!(!s.send(s.logout()).await);
        assert!(s.asks());
        assert_eq!(s.answers(), [], "macOS waits for the user");
        assert!(!s.send(cancel).await);
        assert_eq!(s.answers(), [false]);
        assert!(s.in_transaction());

        // It was answered: what happens later is not about that logout.
        assert!(!s.send(Message::QuitRequested(None)).await);
        assert!(!s.send(Message::CancelDiscard).await);
        assert_eq!(s.answers(), [false]);
    }
}

#[tokio::test]
async fn a_logout_goes_on_after_agreeing() {
    let mut s = setup_with_transaction();
    s.stage().await;
    let _ = s.send(s.logout()).await;
    let quit = s.send(Message::ConfirmDiscard).await;
    assert_eq!(s.answers(), [true]);
    assert!(!quit, "macOS ends the app, and goes on with the logout");
    assert_eq!(s.installs(), 1);
}

#[tokio::test]
async fn a_logout_without_a_transaction_is_not_held_up() {
    let mut s = setup();
    s.stage().await;
    let task = s.app.update(s.logout());
    assert_eq!(s.answers(), [], "first the new version");
    s.settle(task).await;
    assert_eq!(s.installs(), 1);
    assert_eq!(s.answers(), [true]);
}

#[tokio::test]
async fn asking_to_quit_twice_asks_one_question() {
    let mut s = setup_with_transaction();
    for message in [
        Message::CloseRequested,
        Message::QuitRequested(None),
        s.logout(),
        Message::QuitRequested(None),
    ] {
        assert!(!s.send(message).await);
        assert!(s.asks());
        assert_eq!(s.answers(), []);
    }
    assert!(!s.send(Message::CancelDiscard).await);
    assert_eq!(s.app.confirm_discard, None);
    assert_eq!(s.answers(), [false]);
}

#[tokio::test]
async fn quitting_twice_quits_once() {
    let mut s = setup();
    s.stage().await;
    let first = s.app.update(Message::QuitRequested(None));
    let second = s.app.update(Message::QuitRequested(None));
    // The logout comes while the app is quitting already.
    let third = s.app.update(s.logout());
    assert_eq!(s.answers(), []);
    assert!(!s.settle(second).await);
    assert!(!s.settle(third).await);
    s.settle(first).await;
    assert_eq!(s.installs(), 1);
    assert_eq!(s.answers(), [true]);
}

#[tokio::test]
async fn quitting_waits_for_a_save() {
    use datadam::app::updates::UpdateMessage;
    let mut s = setup();
    s.stage().await;
    let save = s
        .app
        .update(Message::Update(UpdateMessage::SetCheck(false)));
    let quit = s.app.update(s.logout());
    assert!(!s.settle(quit).await);
    assert_eq!(s.answers(), [], "the settings are not saved yet");
    assert_eq!(s.installs(), 0);
    s.settle(save).await;
    assert_eq!(s.installs(), 1);
    assert_eq!(s.answers(), [true]);
}

#[tokio::test]
async fn a_save_started_while_quitting_is_waited_for() {
    use datadam::app::updates::UpdateMessage;
    for logout in [false, true] {
        let mut s = setup();
        s.stage().await;
        let quit = if logout {
            s.logout()
        } else {
            Message::CloseRequested
        };
        let quit = s.app.update(quit);
        let save = s
            .app
            .update(Message::Update(UpdateMessage::SetCheck(false)));
        // Everything is closed and installed, but the settings are not saved.
        assert!(!s.settle(quit).await, "logout: {logout}");
        assert_eq!(s.answers(), []);
        // macOS ends the app itself after a logout.
        assert_eq!(s.settle(save).await, !logout);
        let answered: &[bool] = if logout { &[true] } else { &[] };
        assert_eq!(s.answers(), answered);
        assert_eq!(s.installs(), 1, "closed once");
    }
}

#[tokio::test]
async fn the_question_to_quit_is_above_everything_else() {
    let mut s = setup_with_transaction();
    let _ = s
        .app
        .update(Message::Do(Action::NewConnection(DriverKind::MariaDb)));
    assert!(s.app.dialog.is_some());
    let _ = s.app.update(Message::Do(Action::CloseTab(s.tab)));
    let _ = s.send(s.logout()).await;
    assert!(s.asks(), "not about closing the tab any more");
    // Escape is for the question on top.
    let _ = s.send(Message::Escape).await;
    assert_eq!(s.app.confirm_discard, None);
    assert!(s.app.dialog.is_some());
    assert_eq!(s.answers(), [false]);
}

#[tokio::test]
async fn the_question_to_quit_is_above_an_open_submenu() {
    let new_connection = Message::OpenSubmenu {
        menu: Menu::NewConnection,
        focus: false,
    };
    let mut s = setup_with_transaction();
    let _ = s.send(Message::ShowMenuAt(Menu::File, MIDDLE)).await;
    let _ = s.send(new_connection.clone()).await;
    assert!(s.app.menu.as_ref().is_some_and(|m| m.submenu.is_some()));
    let _ = s.send(Message::QuitRequested(None)).await;
    assert!(s.asks());
    assert!(s.app.menu.is_none());
    // The mouse was just on its way to the submenu.
    let _ = s.send(new_connection.clone()).await;
    assert!(s.app.menu.is_none());

    // Even a menu that is open somehow does not cover the question.
    let _ = s.send(Message::ShowMenuAt(Menu::File, MIDDLE)).await;
    let _ = s.send(new_connection).await;
    let settings = datadam::ui::style::settings();
    let mut ui = iced_test::Simulator::with_size(settings, (1280.0, 800.0), s.app.view());
    ui.click("Cancel").unwrap();
    let sent: Vec<Message> = ui.into_messages().collect();
    assert!(matches!(sent[..], [Message::CancelDiscard]), "{sent:?}");
    let _ = s.send(Message::Escape).await;
    assert!(!s.asks());
}

/// Tests do not run on the main thread, so here macOS cannot be watched.
#[cfg(target_os = "macos")]
#[test]
fn the_log_says_when_macos_can_quit_without_asking() {
    let s = setup();
    let lines = s.app.log.iter();
    let warnings = lines.filter(|line| line.contains("Cmd+Q")).count();
    assert_eq!(warnings, 1, "{:?}", s.app.log);
}
