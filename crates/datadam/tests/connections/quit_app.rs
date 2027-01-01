//! Quitting, however it is asked: with the close button, by macOS (Cmd+Q, the
//! menu bar, the Dock), or because the user logs out. How macOS asks is in
//! `platform.rs`; here it only is a message.

use std::sync::{Arc, Mutex};

use datadam::app::{
    Action, App, Doing, LoadedExport, Menu, Message, PendingDiscard, SavedQueryMessage, TabKind,
    ToastKind,
};
use datadam::platform::Logout;
use datadam::worker::Response;
use datadam_core::domain::export::{Block, Format};
use datadam_core::domain::{Cell, Dialect, DriverKind, ResultSet};
use datadam_core::error::DbError;
use datadam_core::error::ExportError;
use datadam_core::ports::Ports;
use datadam_core::testing::{
    FakeConnector, FakeDatabase, FakeInstaller, FakeReleases, InstallerCall, MemoryExports,
    MemorySettings, column_meta, csv, script,
};
use datadam_core::usecase::export_all::ExportJob;
use iced::Task;
use iced::keyboard::key::Named;

use crate::window::{Window, app_with, changed_query, connected, settle, settle_task};

/// Of a window of 1280 by 800: where the question is.
const MIDDLE: iced::Point = iced::Point::new(640.0, 400.0);

/// An app, with what macOS was told about logging out.
struct Setup {
    app: App,
    tab: u64,
    installer: Arc<FakeInstaller>,
    exports: Arc<MemoryExports>,
    answers: Arc<Mutex<Vec<bool>>>,
}

/// The first rows of a result that has more.
fn two_rows() -> ResultSet {
    ResultSet {
        columns: vec![column_meta("id", "INT")],
        rows: vec![vec![Cell::Text("2".into())], vec![Cell::Text("1".into())]].into(),
        truncated: true,
        ..ResultSet::default()
    }
}

/// A connected app with a SQL tab.
fn setup() -> Setup {
    let installer = Arc::new(FakeInstaller::default());
    let exports = Arc::new(MemoryExports::default());
    let mut db = FakeDatabase::default();
    db.result = two_rows();
    let settings = Arc::new(MemorySettings::default());
    settings.saved.lock().unwrap().updates.auto_update = true;
    let mut app = app_with(Ports {
        releases: Arc::new(FakeReleases::default()),
        installer: installer.clone(),
        connector: Arc::new(FakeConnector::to(Arc::new(db))),
        exports: exports.clone(),
        settings,
        ..datadam_core::testing::ports()
    });
    app.motion.enabled = false;
    let conn = connected(&mut app, DriverKind::MariaDb);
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
        exports,
        answers: Arc::default(),
    }
}

fn setup_with_transaction() -> Setup {
    let mut s = setup();
    let _ = s.app.update(Message::ToggleCommitMode(s.tab));
    let tab = s.tab;
    let _ = crate::window::run_sql(&mut s.app, tab, true);
    let _ = s.app.update(Message::Worker(Response::QueryDone {
        tab,
        sql: script(Dialect::MySql, "UPDATE t SET a = 1"),
        result: Ok(vec![].into()),
        lost_session: false,
        in_transaction: Some(true),
        session_database: None,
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
        settle(&mut self.app, message).await
    }

    async fn settle(&mut self, task: Task<Message>) -> bool {
        settle_task(&mut self.app, task).await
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

const SELECT: &str = "SELECT id FROM t";
const FINISHING: &str = "Finishing export…";
const SAVED: &str = "id\n2\n1\n";

/// The user chose a file for loaded rows.
fn export_loaded() -> Message {
    let result = Arc::new(two_rows());
    Message::ExportLoadedTo(Some(Box::new(LoadedExport {
        block: Block::all(&result),
        result,
        format: Format::Csv,
        options: csv(),
        path: "t.csv".into(),
        stop: Arc::default(),
    })))
}

/// An export that can be asked for, of loaded rows or of all rows.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Of {
    Loaded,
    All,
}

impl Setup {
    /// A part of the result of a query is in view.
    async fn with_rows() -> Setup {
        let mut s = setup();
        let conn = s.app.tab(s.tab).unwrap().conn;
        s.app.config.connections[0].password = "secret".into();
        let _ = s.send(Message::Do(Action::Disconnect(conn))).await;
        let open = Action::OpenSql {
            conn,
            database: None,
            sql: SELECT.into(),
        };
        s.send(Message::Do(open)).await;
        let tab = s.app.active_tab.unwrap();
        s.tab = tab;
        s.send(Message::Run { tab, script: false }).await;
        s.app.toasts.clear();
        s
    }

    /// The user chose a file for all rows, or (without a path) copies them.
    fn export_all(&self, path: Option<&str>) -> Message {
        Message::ExportTo {
            tab: self.tab,
            job: Some(Box::new(ExportJob {
                sql: script(Dialect::MySql, SELECT),
                database: None,
                format: Format::Csv,
                options: csv(),
                path: path.map(Into::into),
                line_break: true,
                written: Arc::default(),
                stop: Arc::default(),
            })),
        }
    }

    /// Starts an export. It goes on when the task is run.
    fn export(&mut self, of: Of) -> Task<Message> {
        let message = match of {
            Of::Loaded => export_loaded(),
            Of::All => self.export_all(Some("t.csv")),
        };
        self.app.update(message)
    }

    fn saved(&self) -> Option<String> {
        let saved = self.exports.saved.lock().unwrap();
        saved.get(std::path::Path::new("t.csv")).cloned()
    }

    fn fail_exports(&self) {
        *self.exports.error.lock().unwrap() = Some(ExportError("t.csv: disk full".into()));
    }

    fn shows(&self, label: &str) -> bool {
        let settings = datadam::ui::style::settings();
        let view = self.app.view();
        let mut ui = iced_test::Simulator::with_size(settings, (1280.0, 800.0), view);
        ui.find(label).is_ok()
    }

    fn errors(&self) -> Vec<(&str, &str)> {
        let errors = self
            .app
            .toasts
            .iter()
            .filter(|t| t.kind == ToastKind::Error);
        errors
            .map(|t| (t.title.as_str(), t.body.as_str()))
            .collect()
    }

    async fn waits_for_an_export(of: Of) {
        let mut s = Setup::with_rows().await;
        s.stage().await;
        let export = s.export(of);
        assert!(!s.shows(FINISHING), "{of:?}: nobody quits yet");
        let quit = s.app.update(Message::CloseRequested);
        assert!(!s.settle(quit).await, "{of:?}");
        assert!(s.shows(FINISHING) && s.app.modal_open());
        assert_eq!((s.installs(), s.saved()), (0, None));
        // Asking again, or Escape, changes nothing.
        for message in [Message::QuitRequested(None), Message::Escape] {
            assert!(!s.send(message).await);
            assert!(s.shows(FINISHING));
        }
        assert!(s.settle(export).await, "{of:?}");
        assert_eq!(s.saved().as_deref(), Some(SAVED));
        assert_eq!(s.installs(), 1);
    }
}

#[tokio::test]
async fn quitting_waits_for_an_export() {
    Setup::waits_for_an_export(Of::Loaded).await;
}

#[tokio::test]
async fn quitting_waits_for_an_export_of_all_rows() {
    Setup::waits_for_an_export(Of::All).await;
}

#[tokio::test]
async fn an_export_says_that_it_started_and_where_it_went() {
    let mut s = setup();
    s.app.toasts.clear();
    let export = s.export(Of::Loaded);
    assert_eq!(s.app.log.last().unwrap(), "Exporting to t.csv");
    assert!(s.app.toasts.is_empty());
    assert!(!s.settle(export).await);
    assert_eq!(s.app.log.last().unwrap(), "Exported to t.csv");
    assert_eq!(s.app.toasts.last().unwrap().title, "Exported");
    assert_eq!(s.saved().as_deref(), Some(SAVED));
}

#[tokio::test]
async fn a_logout_waits_for_an_export() {
    let mut s = setup();
    let export = s.export(Of::Loaded);
    s.send(s.logout()).await;
    assert_eq!(s.answers(), []);
    s.settle(export).await;
    assert_eq!(s.answers(), [true]);
}

#[tokio::test]
async fn quitting_waits_for_every_export() {
    let mut s = Setup::with_rows().await;
    let (first, second) = (s.export(Of::Loaded), s.export(Of::All));
    assert!(!s.send(Message::CloseRequested).await);
    assert!(!s.settle(first).await);
    assert!(s.shows(FINISHING));
    assert!(s.settle(second).await);
}

#[tokio::test]
async fn quit_anyway_does_not_wait() {
    for of in [Of::Loaded, Of::All] {
        let mut s = Setup::with_rows().await;
        s.stage().await;
        let export = s.export(of);
        assert!(!s.send(Message::CloseRequested).await);
        let clicked = s.click("Quit anyway");
        assert!(matches!(clicked[..], [Message::QuitAnyway]), "{clicked:?}");
        let quit = s.app.update(Message::QuitAnyway);
        assert!(!s.shows(FINISHING));
        // A second click comes too late.
        assert!(!s.send(Message::QuitAnyway).await);
        assert!(s.settle(quit).await, "{of:?}");
        assert_eq!(s.installs(), 1);

        // What becomes of the export changes nothing, and nobody hears of it.
        s.fail_exports();
        assert!(!s.settle(export).await);
        assert_eq!(s.errors(), [], "{of:?}");
        assert_eq!(s.saved(), None);
        // The log does.
        let logged = |l: &String| l.starts_with("Export failed: ");
        assert!(s.app.log.iter().any(logged), "{of:?}: {:?}", s.app.log);
        assert!(!s.send(Message::CloseRequested).await, "it is quitting");
    }
}

/// An export of loaded rows stops, and leaves no temporary file.
#[tokio::test]
async fn quit_anyway_stops_an_export() {
    let mut s = setup();
    let export = s.export(Of::Loaded);
    let _ = s.app.update(Message::CloseRequested);
    let _ = s.app.update(Message::QuitAnyway);
    s.settle(export).await;
    assert_eq!(s.saved(), None);
}

#[tokio::test]
async fn quit_anyway_still_waits_for_a_save() {
    use datadam::app::updates::UpdateMessage;
    let mut s = setup();
    let _export = s.export(Of::Loaded);
    let save = s
        .app
        .update(Message::Update(UpdateMessage::SetCheck(false)));
    assert!(!s.send(Message::CloseRequested).await);
    assert!(!s.send(Message::QuitAnyway).await);
    assert!(!s.shows(FINISHING), "it is not what this waits for now");
    assert!(s.settle(save).await);
}

#[tokio::test]
async fn a_failed_export_stops_quitting() {
    for of in [Of::Loaded, Of::All] {
        for logout in [false, true] {
            let mut s = Setup::with_rows().await;
            s.stage().await;
            s.fail_exports();
            let export = s.export(of);
            let quit = if logout {
                s.logout()
            } else {
                Message::CloseRequested
            };
            assert!(!s.send(quit).await);
            assert!(!s.settle(export).await, "{of:?}");
            let answers: &[bool] = if logout { &[false] } else { &[] };
            assert_eq!(s.answers(), answers);
            assert_eq!(s.errors(), [("Export failed", "t.csv: disk full")]);
            assert!(!s.shows(FINISHING));
            assert_eq!(s.installs(), 0);

            // It can be tried again, and Datadam can quit.
            *s.exports.error.lock().unwrap() = None;
            let export = s.export(of);
            s.settle(export).await;
            assert_eq!(s.saved().as_deref(), Some(SAVED));
            assert!(s.send(Message::CloseRequested).await);
            assert_eq!(s.installs(), 1);
        }
    }
}

#[tokio::test]
async fn no_export_starts_while_quitting() {
    let mut s = Setup::with_rows().await;
    let running = s.export(Of::Loaded);
    let _ = s.app.update(Message::CloseRequested);
    for of in [Of::Loaded, Of::All] {
        s.app.toasts.clear();
        let refused = s.export(of);
        s.settle(refused).await;
        assert_eq!(s.saved(), None, "{of:?}");
        let expect = [("Nothing was exported", "Datadam is about to close.")];
        assert_eq!(s.errors(), expect);
        let tab = s.app.tab(s.tab).unwrap();
        assert!(!tab.kind.is_busy());
    }
    assert!(s.settle(running).await);
}

#[tokio::test]
async fn quitting_does_not_wait_for_a_sort() {
    let mut s = Setup::with_rows().await;
    let sort = s.app.update(Message::SortColumn(s.tab, 0));
    assert!(s.send(Message::CloseRequested).await);
    drop(sort);
}

/// Its text is dropped, like that of a copy of loaded rows.
#[tokio::test]
async fn quitting_does_not_wait_for_a_copy_of_all_rows() {
    let mut s = Setup::with_rows().await;
    let copy = s.app.update(s.export_all(None));
    let query = s.app.tab(s.tab).unwrap().kind.query().unwrap();
    assert!(matches!(query.doing, Doing::Export(_)));
    assert!(s.send(Message::CloseRequested).await);
    drop(copy);
}

#[tokio::test]
async fn a_failed_copy_does_not_stop_quitting() {
    let mut s = Setup::with_rows().await;
    let export = s.export(Of::Loaded);
    let _ = s.app.update(Message::CloseRequested);
    let failed = Response::Exported {
        tab: s.tab,
        sql: script(Dialect::MySql, SELECT),
        copy: Some(1),
        result: Err(DbError::Other("gone".into())),
        lost_session: false,
        in_transaction: None,
    };
    assert!(!s.send(Message::Worker(failed)).await);
    assert!(s.shows(FINISHING));
    assert!(s.settle(export).await);
}

#[tokio::test]
async fn the_question_comes_before_the_waiting() {
    let mut s = setup_with_transaction();
    let export = s.export(Of::Loaded);
    assert!(!s.send(Message::CloseRequested).await);
    assert!(s.asks() && !s.shows(FINISHING));
    let mut window = Window::new(s.app, (1280.0, 800.0));
    // From "Cancel" to the other button.
    window.key(Named::Tab);
    window.key(Named::Enter);
    let sent = |w: &Window| format!("{:?}", w.sent.last());
    assert_eq!(sent(&window), "Some(ConfirmDiscard)");
    assert!(window.shows(FINISHING));
    // Enter was held a bit long: that is not for the button that is there now.
    window.key(Named::Enter);
    window.key(Named::Escape);
    assert_eq!(sent(&window), "Some(ConfirmDiscard)");
    assert!(window.shows(FINISHING));
    // The keyboard can still get there.
    window.key(Named::Tab);
    window.key(Named::Enter);
    assert_eq!(sent(&window), "Some(QuitAnyway)");
    drop(export);
}

#[tokio::test]
async fn what_is_below_the_layer_gets_no_clicks_or_keys() {
    let mut s = Setup::with_rows().await;
    let _export = s.export(Of::Loaded);
    let mut window = Window::new(s.app, (1280.0, 800.0));
    window.click("File");
    assert!(
        window.app.menu.take().is_some(),
        "without the layer it opens"
    );
    let run = window.bounds("▶ Run").expect("the button of the SQL tab");
    let _ = window.app.update(Message::CloseRequested);
    window.sent.clear();
    window.click("File");
    window.click_at(run.center());
    for key in [Named::Enter, Named::Space, Named::ArrowDown] {
        window.key(key);
    }
    assert!(window.sent.is_empty(), "{:?}", window.sent);
    let tabs = window.app.tabs.len();
    for shortcut in [
        Message::RunActive { script: false },
        Message::CopySelection,
        Message::Navigate { forward: false },
    ] {
        let _ = window.app.update(shortcut);
    }
    let tab = window.app.tabs.last().unwrap();
    assert!(!tab.kind.is_busy() && window.app.tabs.len() == tabs);
}

// Saved queries with changes. What is asked is in `sql/saved_query_closing_app.rs`.

impl Setup {
    async fn change_query(&mut self, name: &str) -> u64 {
        let conn = self.app.tab(self.tab).unwrap().conn;
        changed_query(&mut self.app, conn, name, "SELECT 2").await
    }

    async fn answer(&mut self, answer: SavedQueryMessage) -> bool {
        self.send(Message::SavedQueries(answer)).await
    }

    fn asks_to_save(&self) -> bool {
        self.app.leave_question().is_some()
    }
}

#[tokio::test]
async fn a_logout_waits_for_the_saved_queries() {
    let mut s = setup_with_transaction();
    // The run that began it has no WHERE.
    s.app.confirm_run = None;
    s.change_query("a").await;
    s.change_query("b").await;
    assert!(!s.send(s.logout()).await);
    assert!(s.asks_to_save());
    let save = Message::SavedQueries(SavedQueryMessage::SaveAndClose);
    let save = s.app.update(save);
    assert_eq!(s.answers(), [], "the first is not saved yet");
    s.settle(save).await;
    assert!(s.asks() && !s.asks_to_save(), "then the transaction");
    assert_eq!(s.answers(), []);
    s.send(Message::ConfirmDiscard).await;
    assert_eq!(s.answers(), [true]);
}

#[tokio::test]
async fn a_query_that_is_not_saved_cancels_the_logout() {
    // Cancelled, or not possible.
    for (text, answer) in [
        ("SELECT 2", SavedQueryMessage::CancelLeaving),
        ("DELETE FROM t", SavedQueryMessage::SaveAndClose),
    ] {
        let mut s = setup();
        let conn = s.app.tab(s.tab).unwrap().conn;
        let tab = changed_query(&mut s.app, conn, "a", text).await;
        assert!(!s.send(s.logout()).await);
        assert_eq!(s.answers(), []);
        assert!(!s.answer(answer).await);
        assert_eq!(s.answers(), [false]);
        assert!(s.app.tab(tab).is_some() && !s.app.modal_open());
    }
}

#[tokio::test]
async fn quitting_saves_queries_and_then_waits_for_an_export() {
    let mut s = Setup::with_rows().await;
    s.stage().await;
    let export = s.export(Of::Loaded);
    s.change_query("a").await;
    assert!(!s.send(Message::CloseRequested).await);
    assert!(s.asks_to_save() && !s.shows(FINISHING));
    assert!(!s.answer(SavedQueryMessage::SaveAndClose).await);
    assert!(s.shows(FINISHING));
    assert_eq!(s.installs(), 0);
    assert!(s.settle(export).await);
    assert_eq!(s.installs(), 1);
    assert_eq!(s.saved().as_deref(), Some(SAVED));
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
