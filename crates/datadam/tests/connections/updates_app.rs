//! Updating Datadam from within the app: the Help menu, the strip under the
//! menu bar, installing on quit and restarting. The rules themselves are
//! tested in `datadam_core::usecase::update`.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;

use datadam::app::updates::UpdateMessage;
use datadam::app::{
    Action, App, LeaveQuestion, LoadedExport, Menu, Message, OpenMenu, PendingDiscard,
    SavedQueryMessage, TabKind,
};
use datadam::version;
use datadam::worker::{Response, before_start};
use datadam_core::domain::export::{Block, Format};
use datadam_core::domain::{
    Blocked, ConnectionConfig, Dialect, DriverKind, Progress, Release, ResultSet, ServerInfo,
    UpdateSettings, Version,
};
use datadam_core::error::{ExportError, OpenError, UpdateError};
use datadam_core::ports::{Installer, Ports, ReleaseSource};
use datadam_core::testing::{
    FakeInstaller, FakeLicenses, FakeReleases, InstallerCall, MemoryExports, MemoryQueries,
    MemorySettings, column_meta, csv, script,
};
use datadam_core::usecase::export_all::ExportJob;
use datadam_core::usecase::update::State;
use iced::{Point, Task};
use iced_test::selector::Candidate;

use crate::window::{add_connection, app_with, changed_query, retype, settle_task as settle};

const NEW: &str = "99.0.0";
const LICENSES: &str = "Licenses";

fn new_version() -> Version {
    NEW.parse().unwrap()
}

fn release() -> Release {
    Release {
        version: new_version(),
        platform: "macos-arm64".into(),
        file: "Datadam.zip".into(),
        size: 9_123_456,
        sha256: "0".repeat(64),
        notes: "Exports are twice as fast".into(),
    }
}

/// An app with fakes that the test can look into.
struct Setup {
    app: App,
    ports: Ports,
    releases: Arc<FakeReleases>,
    installer: Arc<FakeInstaller>,
    settings: Arc<MemorySettings>,
    exports: Arc<MemoryExports>,
    queries: Arc<MemoryQueries>,
}

/// An app that can update, with `release()` published. Without animations: a
/// menu that is still moving in would miss a click.
fn setup_with(settings: UpdateSettings, blocked: Option<Blocked>) -> Setup {
    let releases = Arc::new(FakeReleases::offering(release()));
    let installer = Arc::new(FakeInstaller::default());
    *installer.blocked.lock().unwrap() = blocked;
    let store = Arc::new(MemorySettings::default());
    store.saved.lock().unwrap().updates = settings;
    let exports = Arc::new(MemoryExports::default());
    let queries = Arc::new(MemoryQueries::default());
    let ports = Ports {
        queries: queries.clone(),
        exports: exports.clone(),
        releases: releases.clone(),
        installer: installer.clone(),
        settings: store.clone(),
        ..datadam_core::testing::ports()
    };
    let mut app = app_with(ports.clone());
    app.motion.enabled = false;
    Setup {
        app,
        ports,
        releases,
        installer,
        settings: store,
        exports,
        queries,
    }
}

fn setup() -> Setup {
    setup_with(UpdateSettings::default(), None)
}

fn auto() -> UpdateSettings {
    UpdateSettings {
        auto_update: true,
        ..UpdateSettings::default()
    }
}

fn update(app: &mut App, message: UpdateMessage) -> Task<Message> {
    app.update(Message::Update(message))
}

fn answer(app: &mut App, response: Response) -> Task<Message> {
    app.update(Message::Worker(response))
}

fn calls(setup: &Setup) -> Vec<InstallerCall> {
    setup.installer.calls.lock().unwrap().clone()
}

fn simulator(app: &App) -> iced_test::Simulator<'_, Message> {
    iced_test::Simulator::with_size(datadam::ui::style::settings(), (1280.0, 800.0), app.view())
}

fn shows(app: &App, text: &str) -> bool {
    simulator(app).find(text).is_ok()
}

/// Clicks `label` and returns what it sends.
fn click(app: &App, label: &str) -> Vec<Message> {
    let mut ui = simulator(app);
    ui.click(label).unwrap_or_else(|e| panic!("{label}: {e}"));
    ui.into_messages().collect()
}

/// Clicks `label` and lets everything that follows happen. Returns whether
/// the app quit.
async fn press(app: &mut App, label: &str) -> bool {
    let messages = click(app, label);
    assert!(!messages.is_empty(), "{label} does nothing");
    let mut quit = false;
    for message in messages {
        let task = app.update(message);
        quit |= settle(app, task).await;
    }
    quit
}

const BUTTONS: [&str; 7] = [
    "What's new",
    "Update",
    "Later",
    "Cancel",
    "Restart now",
    "Try again",
    "Copy link",
];

/// The strip shows this text and exactly these buttons, and they work.
fn assert_strip(app: &App, text: &str, buttons: &[&str]) {
    assert!(shows(app, text), "{text:?} is not shown");
    for label in BUTTONS {
        assert_eq!(shows(app, label), buttons.contains(&label), "{label}");
    }
    for label in buttons {
        assert!(!click(app, label).is_empty(), "{label} does nothing");
    }
}

/// The user asked for a check, and 99.0.0 was found.
fn available_with(settings: UpdateSettings, blocked: Option<Blocked>) -> Setup {
    let mut s = setup_with(settings, blocked);
    let _ = update(&mut s.app, UpdateMessage::CheckNow);
    let _ = answer(&mut s.app, Response::UpdateChecked(Ok(release())));
    s
}

fn available() -> Setup {
    available_with(UpdateSettings::default(), None)
}

fn preparing() -> Setup {
    let mut s = available();
    let _ = update(&mut s.app, UpdateMessage::Update);
    s
}

fn staged() -> Setup {
    let mut s = available_with(auto(), None);
    let _ = answer(&mut s.app, Response::UpdatePrepared(Ok(())));
    *s.installer.staged.lock().unwrap() = Some(new_version());
    assert!(matches!(s.app.updates.updater.state(), State::Staged(_)));
    s
}

fn installed() -> Setup {
    let mut s = preparing();
    let _ = answer(&mut s.app, Response::UpdatePrepared(Ok(())));
    let _ = answer(&mut s.app, Response::UpdateInstalled(Ok(new_version())));
    s
}

/// The new version is installed, and there is a SQL tab on a server.
fn with_sql(sql: &str) -> (Setup, u64) {
    let mut s = installed();
    let c = ConnectionConfig::new(DriverKind::MariaDb);
    let conn = c.id;
    s.app.config.upsert(c);
    let info = ServerInfo {
        version: "11.4.5-MariaDB".into(),
        flavor: DriverKind::MariaDb,
    };
    let _ = answer(&mut s.app, Response::Connected(conn, Ok(info)));
    let _ = s.app.update(Message::Do(Action::OpenSql {
        conn,
        database: None,
        sql: sql.into(),
    }));
    let tab = s.app.active_tab.unwrap();
    (s, tab)
}

const WRITE: &str = "UPDATE t SET a = 1 WHERE id = 1";

/// Connects and runs a write in a new SQL tab, which leaves a transaction open.
fn open_transaction(app: &mut App) -> u64 {
    let conn = add_connection(app, DriverKind::MariaDb);
    let _ = answer(
        app,
        Response::Connected(
            conn,
            Ok(ServerInfo {
                version: "11.4.5-MariaDB".into(),
                flavor: DriverKind::MariaDb,
            }),
        ),
    );
    let _ = app.update(Message::Do(Action::OpenSql {
        conn,
        database: None,
        sql: WRITE.into(),
    }));
    let tab = app.active_tab.unwrap();
    write_in(app, tab);
    tab
}

/// Runs a write in this SQL tab, which leaves a transaction open.
fn write_in(app: &mut App, tab: u64) {
    let _ = crate::window::run_sql(app, tab, true);
    let _ = answer(
        app,
        Response::QueryDone {
            tab,
            sql: script(Dialect::MySql, WRITE),
            result: Ok(vec![].into()),
            lost_session: false,
            in_transaction: Some(true),
            session_database: None,
        },
    );
    assert!(has_open_transaction(app, tab));
}

fn commit(app: &mut App, tab: u64) {
    let _ = answer(
        app,
        Response::TransactionEnded {
            tab,
            commit: true,
            result: Ok(()),
            in_transaction: Some(false),
            lost_session: false,
        },
    );
    assert!(!has_open_transaction(app, tab));
}

fn has_open_transaction(app: &App, tab: u64) -> bool {
    app.tab(tab)
        .is_some_and(|t| matches!(&t.kind, TabKind::Sql(s) if s.tx.open))
}

// The strip

#[test]
fn nothing_shows_until_there_is_something_to_say() {
    let mut s = setup();
    assert!(BUTTONS.iter().all(|label| !shows(&s.app, label)));
    let _ = update(&mut s.app, UpdateMessage::CheckNow);
    assert!(BUTTONS.iter().all(|label| !shows(&s.app, label)));
}

#[test]
fn an_available_version_is_offered() {
    assert_strip(
        &available().app,
        "Datadam 99.0.0 is available",
        &["What's new", "Update", "Later"],
    );
}

#[test]
fn a_translocated_copy_says_where_to_move_it() {
    let s = available_with(UpdateSettings::default(), Some(Blocked::Translocated));
    assert_strip(
        &s.app,
        "Datadam 99.0.0 is available. Move Datadam to your Applications folder with Finder and \
         open it there to update.",
        &["What's new", "Later"],
    );
}

#[test]
fn a_copy_that_may_not_be_changed_gives_the_link() {
    let blocked = Blocked::NotWritable("/Applications".into());
    let s = available_with(UpdateSettings::default(), Some(blocked));
    assert_strip(
        &s.app,
        "Datadam 99.0.0 is available, but you may not change /Applications. Download it from the \
         releases page.",
        &["What's new", "Copy link", "Later"],
    );
    assert!(matches!(
        &click(&s.app, "Copy link")[..],
        [Message::Copy(link, _)] if link.starts_with("https://") && link.ends_with("/releases")
    ));
}

#[test]
fn a_download_shows_how_far_it_is_and_can_be_cancelled() {
    let mut s = preparing();
    let State::Preparing { progress, .. } = s.app.updates.updater.state() else {
        panic!()
    };
    let progress = progress.clone();
    progress.add(4_300_000);
    assert_strip(
        &s.app,
        "Downloading Datadam 99.0.0… 4.1 of 8.7 MB",
        &["Cancel"],
    );
    for message in click(&s.app, "Cancel") {
        let _ = s.app.update(message);
    }
    assert!(progress.is_cancelled());
    assert!(click(&s.app, "Cancel").is_empty(), "it is stopping already");
    let _ = answer(
        &mut s.app,
        Response::UpdatePrepared(Err(UpdateError::Cancelled)),
    );
    assert!(shows(&s.app, "Datadam 99.0.0 is available"));
}

#[test]
fn installing_has_no_buttons() {
    let mut s = preparing();
    let _ = answer(&mut s.app, Response::UpdatePrepared(Ok(())));
    assert_strip(&s.app, "Installing Datadam 99.0.0…", &[]);
}

#[test]
fn a_staged_version_waits_for_the_quit() {
    assert_strip(
        &staged().app,
        "Datadam 99.0.0 is ready. It is installed when you quit.",
        &["What's new", "Restart now", "Later"],
    );
}

#[test]
fn an_installed_version_asks_for_a_restart() {
    assert_strip(
        &installed().app,
        "Datadam 99.0.0 is installed. Restart to use it.",
        &["Restart now", "Later"],
    );
}

#[test]
fn every_failure_has_its_reason_and_its_details_are_in_the_log() {
    for (error, reason, detail) in [
        (
            UpdateError::Unreachable("dns".into()),
            "The update server could not be reached",
            "dns",
        ),
        (
            UpdateError::NoRelease,
            "No release has been published yet",
            "",
        ),
        (
            UpdateError::Server("HTTP 500".into()),
            "The update server gave an unexpected answer",
            "HTTP 500",
        ),
        (
            UpdateError::Untrusted("hash".into()),
            "The download could not be verified, so it was not installed",
            "hash",
        ),
        (UpdateError::DiskFull, "There is not enough disk space", ""),
        (UpdateError::Busy, "Another Datadam is updating", ""),
        (
            UpdateError::Install("ditto failed.".into()),
            "ditto failed",
            "ditto",
        ),
    ] {
        let mut s = preparing();
        let _ = answer(&mut s.app, Response::UpdatePrepared(Err(error)));
        assert_strip(
            &s.app,
            &format!("Updating failed: {reason}. You can keep using this version."),
            &["Try again", "Later"],
        );
        let line = s.app.log.last().unwrap();
        assert!(line.contains(reason) && line.contains(detail), "{line}");
    }
}

/// The longest text, in the smallest window `main.rs` allows.
#[test]
fn a_long_text_leaves_room_for_its_buttons() {
    let folder = "/Users/someone/Applications/Database tools".into();
    let s = available_with(
        UpdateSettings::default(),
        Some(Blocked::NotWritable(folder)),
    );
    let settings = datadam::ui::style::settings();
    let mut ui = iced_test::Simulator::with_size(settings, (800.0, 500.0), s.app.view());
    for label in ["What's new", "Copy link", "Later"] {
        let found = ui.find(label).unwrap();
        let (all, seen) = (found.bounds(), found.visible_bounds().expect("on screen"));
        assert!((all.width - seen.width).abs() < 0.1, "{label} is cut off");
        assert!(all.height < 30.0, "{label} wraps: {all:?}");
    }
}

#[test]
fn whats_new_unfolds_the_notes() {
    let mut s = available();
    let keychain = "After an update macOS may ask for your keychain password once.";
    assert!(!shows(&s.app, "Exports are twice as fast"));
    for message in click(&s.app, "What's new") {
        let _ = s.app.update(message);
    }
    assert!(shows(&s.app, "Exports are twice as fast") && shows(&s.app, keychain));
    for message in click(&s.app, "What's new") {
        let _ = s.app.update(message);
    }
    assert!(!shows(&s.app, "Exports are twice as fast") && !shows(&s.app, keychain));
}

#[test]
fn long_notes_leave_room_for_the_work() {
    let mut s = setup();
    let _ = update(&mut s.app, UpdateMessage::CheckNow);
    let long = Release {
        notes: "A line\n".repeat(500) + "The end",
        ..release()
    };
    let _ = answer(&mut s.app, Response::UpdateChecked(Ok(long)));
    let _ = update(&mut s.app, UpdateMessage::ToggleNotes);
    let mut ui = simulator(&s.app);
    let below = ui
        .find("After an update macOS may ask for your keychain password once.")
        .unwrap();
    assert!(below.bounds().y < 300.0, "{:?}", below.bounds());
}

#[test]
fn later_hides_the_strip_and_a_check_brings_it_back() {
    let mut s = staged();
    for message in click(&s.app, "Later") {
        let _ = s.app.update(message);
    }
    assert!(!shows(&s.app, "Restart now"));
    let _ = update(&mut s.app, UpdateMessage::CheckNow);
    assert!(shows(&s.app, "Restart now"));
}

/// Clicks at `at`, types a letter, lets the strip come, and types another.
/// Returns whether each letter sent a message that `counts`. Widget state goes
/// by position, so a strip that comes must not move what is around it.
#[allow(clippy::disallowed_methods, reason = "a test waits for its renderer")]
fn types_before_and_after_the_strip(
    app: &mut App,
    at: Point,
    counts: fn(&Message) -> bool,
) -> [bool; 2] {
    use iced_test::core::renderer::Headless;
    use iced_test::core::{Size, clipboard, mouse};
    use iced_test::runtime::{UserInterface, user_interface::Cache};

    let mut renderer = iced_test::futures::futures::executor::block_on(
        <iced::Renderer as Headless>::new(iced::Font::DEFAULT, 14.0.into(), Some("tiny-skia")),
    )
    .unwrap();
    let mut cache = Cache::default();
    // Sends the events to the view as it is now, and keeps the widget state.
    let mut send = |app: &App, events: Vec<iced::Event>| {
        let size = Size::new(1280.0, 800.0);
        let state = std::mem::take(&mut cache);
        let mut ui = UserInterface::build(app.view(), size, state, &mut renderer);
        let mut messages = Vec::new();
        let _ = ui.update(
            &events,
            mouse::Cursor::Available(at),
            &mut renderer,
            &mut clipboard::Null,
            &mut messages,
        );
        cache = ui.into_cache();
        messages.iter().any(counts)
    };
    let letter = || iced_test::simulator::typewrite("a").collect();

    // iced's pane grid only keeps widget state from its second frame on, and
    // the SQL editor is in a grid within a grid.
    send(app, Vec::new());
    send(app, Vec::new());
    send(app, iced_test::simulator::click().collect());
    let before = send(app, letter());
    let _ = update(app, UpdateMessage::CheckNow);
    let _ = answer(app, Response::UpdateChecked(Ok(release())));
    assert!(app.updates.updater.notice());
    [before, send(app, letter())]
}

#[test]
fn an_open_dialog_keeps_its_focus_when_the_strip_comes() {
    let mut app = setup().app;
    let _ = app.update(Message::Do(Action::NewConnection(DriverKind::MySql)));
    let name = datadam::ui::connection_dialog::name_input_id();
    let at = simulator(&app).find(name).unwrap().bounds().center();
    let typed = types_before_and_after_the_strip(&mut app, at, |m| matches!(m, Message::Dialog(_)));
    assert_eq!(typed, [true, true]);
}

#[test]
fn the_sql_editor_keeps_its_focus_when_the_strip_comes() {
    let mut app = setup().app;
    open_transaction(&mut app);
    // In the editor, which fills the upper right of the window.
    let at = Point::new(800.0, 200.0);
    let typed =
        types_before_and_after_the_strip(&mut app, at, |m| matches!(m, Message::Editor(..)));
    assert_eq!(typed, [true, true]);
}

// The Help menu

fn help(app: &mut App) {
    app.menu = Some(OpenMenu {
        menu: Menu::Help,
        at: Point::new(200.0, 32.0),
        opened: std::time::Instant::now(),
        focus: false,
        submenu: None,
        over: None,
        resting: None,
    });
}

const CHECK: &str = "Check for updates…";

/// Whether a menu entry is greyed out: a click only closes the menu.
fn greyed_out(app: &App, label: &str) -> bool {
    !click(app, label)
        .iter()
        .any(|m| matches!(m, Message::Update(_)))
}

/// Whether there is a check mark on the line of this menu entry.
fn is_checked(app: &App, label: &str) -> bool {
    let mut ui = simulator(app);
    let y = ui.find(label).unwrap().bounds().center_y();
    ui.find(move |found: Candidate<'_>| match found {
        Candidate::Text {
            content: "✔",
            bounds,
            ..
        } => ((bounds.center_y() - y).abs() < 5.0).then_some(()),
        _ => None,
    })
    .is_ok()
}

#[test]
fn the_labels_in_the_help_menu_line_up() {
    let mut s = setup();
    help(&mut s.app);
    assert!(is_checked(&s.app, "Check automatically"));
    assert!(!is_checked(&s.app, "Update automatically"));
    let mut ui = simulator(&s.app);
    let version = format!("Datadam {}", version());
    let mut left = |label: &str| ui.find(label).unwrap().bounds().x;
    let first = left(CHECK);
    for label in ["Check automatically", "Update automatically", &version] {
        assert_eq!(left(label), first, "{label}");
    }
}

#[test]
fn the_menu_bar_has_help() {
    assert!(matches!(
        click(&setup().app, "Help")[..],
        [Message::ShowMenuAt(Menu::Help, _)]
    ));
}

#[test]
fn the_help_menu_checks_and_shows_the_version() {
    let mut s = setup();
    help(&mut s.app);
    let version = format!("Datadam {}", version());
    assert!(shows(&s.app, &version));
    assert!(greyed_out(&s.app, &version));
    for message in click(&s.app, CHECK) {
        let _ = s.app.update(message);
    }
    assert!(s.app.menu.is_none());
    assert!(matches!(
        s.app.updates.updater.state(),
        State::Checking { asked: true }
    ));
    // A second check waits for the first one.
    help(&mut s.app);
    assert!(greyed_out(&s.app, CHECK));
}

#[tokio::test]
async fn the_help_menu_changes_the_settings() {
    let mut s = setup();
    help(&mut s.app);
    press(&mut s.app, "Update automatically").await;
    assert!(s.app.menu.is_none());
    assert_eq!(s.settings.saved.lock().unwrap().updates, auto());
    help(&mut s.app);
    assert!(is_checked(&s.app, "Update automatically"));
    press(&mut s.app, "Check automatically").await;
    let saved = s.settings.saved.lock().unwrap().updates.clone();
    assert!(!saved.check_updates && saved.auto_update);
    help(&mut s.app);
    assert!(!is_checked(&s.app, "Check automatically"));
}

#[tokio::test]
async fn the_help_menu_opens_the_licenses() {
    let app_with_licenses = |there: bool| {
        let licenses = Arc::new(FakeLicenses {
            there,
            ..FakeLicenses::default()
        });
        let mut app = app_with(Ports {
            licenses: licenses.clone(),
            ..datadam_core::testing::ports()
        });
        app.motion.enabled = false;
        help(&mut app);
        (app, licenses)
    };
    // A Datadam that someone built has no file.
    let (app, _) = app_with_licenses(false);
    assert!(!shows(&app, LICENSES));

    let (mut app, licenses) = app_with_licenses(true);
    press(&mut app, LICENSES).await;
    assert!(app.menu.is_none());
    assert_eq!(licenses.opened.load(Ordering::SeqCst), 1);
    assert!(app.toasts.is_empty());

    *licenses.error.lock().unwrap() = Some(OpenError("It is gone".into()));
    help(&mut app);
    press(&mut app, LICENSES).await;
    assert_eq!(licenses.opened.load(Ordering::SeqCst), 2);
    assert!(shows(&app, "Could not open the licenses"));
    assert!(shows(&app, "It is gone"));
}

#[test]
fn a_blocked_copy_says_why_in_the_help_menu() {
    for (blocked, reason) in [
        (Blocked::NoKey, "Updates: no signing key"),
        (Blocked::Platform, "Updates: not on this system"),
        (Blocked::NotBundled, "Updates: only in Datadam.app"),
    ] {
        let mut s = setup_with(UpdateSettings::default(), Some(blocked));
        help(&mut s.app);
        for label in [CHECK, "Check automatically", "Update automatically", reason] {
            assert!(greyed_out(&s.app, label), "{label} works");
        }
        let mut ui = simulator(&s.app);
        let mut height = |label: &str| ui.find(label).unwrap().bounds().height;
        assert_eq!(height(reason), height(CHECK), "{reason} fits on a line");
    }
    for blocked in [Blocked::Translocated, Blocked::NotWritable("/x".into())] {
        let mut s = setup_with(UpdateSettings::default(), Some(blocked));
        help(&mut s.app);
        assert!(!greyed_out(&s.app, CHECK));
    }
}

#[test]
fn a_source_that_is_not_ready_blocks_too() {
    let releases = FakeReleases::default();
    *releases.blocked.lock().unwrap() = Some(Blocked::NoKey);
    let app = app_with(Ports {
        releases: Arc::new(releases),
        installer: Arc::new(FakeInstaller::default()),
        ..datadam_core::testing::ports()
    });
    assert_eq!(app.updates.updater.blocked(), Some(&Blocked::NoKey));
}

// Checking

#[tokio::test]
async fn an_asked_check_always_gets_an_answer() {
    let mut s = setup();
    s.releases.release.lock().unwrap().as_mut().unwrap().version = version();
    let task = update(&mut s.app, UpdateMessage::CheckNow);
    settle(&mut s.app, task).await;
    let toast = s.app.toasts.last().unwrap();
    assert_eq!(toast.title, "Datadam is up to date");
    let body = format!("You have the newest version, {}.", version());
    assert_eq!(toast.body, body);

    *s.releases.latest_error.lock().unwrap() = Some(UpdateError::Unreachable("dns".into()));
    let task = update(&mut s.app, UpdateMessage::CheckNow);
    settle(&mut s.app, task).await;
    let toast = s.app.toasts.last().unwrap();
    assert_eq!(toast.title, "Could not check for updates");
    assert_eq!(toast.body, "The update server could not be reached");
    assert!(s.app.log.last().unwrap().contains("dns"));
}

#[tokio::test]
async fn a_start_checks_and_only_offers_the_new_version() {
    let mut s = setup();
    let task = update(&mut s.app, UpdateMessage::Started);
    assert!(!settle(&mut s.app, task).await);
    assert!(matches!(s.app.updates.updater.state(), State::Available(_)));
    assert!(s.releases.fetched.lock().unwrap().is_empty());
    // What the last update left behind is gone: this version has started.
    assert_eq!(calls(&s), [InstallerCall::CleanUp]);
}

#[tokio::test]
async fn a_failed_check_at_the_start_is_only_logged() {
    let mut s = setup();
    *s.releases.latest_error.lock().unwrap() = Some(UpdateError::Unreachable("dns".into()));
    let task = update(&mut s.app, UpdateMessage::Started);
    settle(&mut s.app, task).await;
    assert!(s.app.toasts.is_empty());
    assert!(s.app.log.last().unwrap().contains("dns"));
}

const DAY: u64 = 24 * 60 * 60;

/// It is this many seconds from now.
async fn time(s: &mut Setup, later: u64) {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap();
    // Not to the second: the app looked at the clock a moment earlier.
    let task = update(&mut s.app, UpdateMessage::Time(now.as_secs() + later));
    settle(&mut s.app, task).await;
}

async fn send(s: &mut Setup, message: UpdateMessage) {
    let task = update(&mut s.app, message);
    settle(&mut s.app, task).await;
}

fn checks(s: &Setup) -> usize {
    *s.releases.checks.lock().unwrap()
}

#[tokio::test]
async fn an_open_datadam_checks_again_after_a_day() {
    let mut s = setup();
    let new = s.releases.release.lock().unwrap().take();
    send(&mut s, UpdateMessage::Started).await;
    time(&mut s, DAY - 60).await;
    assert_eq!(checks(&s), 1);
    *s.releases.release.lock().unwrap() = new;
    time(&mut s, DAY).await;
    assert_eq!(checks(&s), 2);
    assert!(shows(&s.app, "Datadam 99.0.0 is available"));
    assert!(s.app.toasts.is_empty());
}

#[tokio::test]
async fn with_checking_off_nothing_is_sent_until_it_is_turned_on() {
    let mut s = setup_with(
        UpdateSettings {
            check_updates: false,
            ..auto()
        },
        None,
    );
    send(&mut s, UpdateMessage::Started).await;
    time(&mut s, 3 * DAY).await;
    assert_eq!(checks(&s), 0);
    send(&mut s, UpdateMessage::SetCheck(true)).await;
    assert_eq!(checks(&s), 1, "at once");
    assert!(s.settings.saved.lock().unwrap().updates.check_updates);
    send(&mut s, UpdateMessage::SetCheck(false)).await;
    send(&mut s, UpdateMessage::SetCheck(true)).await;
    assert_eq!(checks(&s), 1, "there was an answer today");
}

#[tokio::test]
async fn no_check_overtakes_the_clean_up_at_the_start() {
    let mut s = setup();
    let clean_up = update(&mut s.app, UpdateMessage::Started);
    time(&mut s, 0).await;
    send(&mut s, UpdateMessage::SetCheck(false)).await;
    send(&mut s, UpdateMessage::SetCheck(true)).await;
    assert_eq!(checks(&s), 0);
    settle(&mut s.app, clean_up).await;
    assert_eq!(checks(&s), 1);
}

#[test]
fn a_timer_runs_only_while_datadam_checks_by_itself() {
    let timers = |app: &App| iced::advanced::subscription::into_recipes(app.subscription()).len();
    let off = UpdateSettings {
        check_updates: false,
        ..auto()
    };
    let without = timers(&setup_with(off, None).app);
    for blocked in [Blocked::NoKey, Blocked::Platform, Blocked::NotBundled] {
        let s = setup_with(auto(), Some(blocked));
        assert_eq!(timers(&s.app), without);
    }
    let mut s = setup();
    assert_eq!(timers(&s.app), without + 1);
    let _ = update(&mut s.app, UpdateMessage::SetCheck(false));
    assert_eq!(timers(&s.app), without);
}

#[tokio::test]
async fn the_daily_check_does_not_fold_the_notes_someone_reads() {
    let mut s = setup();
    send(&mut s, UpdateMessage::Started).await;
    send(&mut s, UpdateMessage::ToggleNotes).await;
    time(&mut s, DAY).await;
    assert_eq!(checks(&s), 2);
    assert!(shows(&s.app, "Exports are twice as fast"));
    s.releases.release.lock().unwrap().as_mut().unwrap().version = "99.0.1".parse().unwrap();
    time(&mut s, 2 * DAY).await;
    assert!(shows(&s.app, "Datadam 99.0.1 is available"));
    assert!(!shows(&s.app, "Exports are twice as fast"));
}

#[tokio::test]
async fn a_start_keeps_a_version_that_is_staged() {
    let mut s = setup();
    *s.installer.staged.lock().unwrap() = Some(new_version());
    let task = update(&mut s.app, UpdateMessage::Started);
    settle(&mut s.app, task).await;
    assert!(!calls(&s).contains(&InstallerCall::CleanUp));
}

// Updating

#[tokio::test]
async fn one_click_updates_and_another_restarts() {
    use InstallerCall::{Begin, Install, Relaunch, Stage};
    let mut s = available();
    assert!(!press(&mut s.app, "Update").await);
    assert!(shows(
        &s.app,
        "Datadam 99.0.0 is installed. Restart to use it."
    ));
    assert_eq!(calls(&s), [Begin, Stage, Install]);
    assert!(press(&mut s.app, "Restart now").await, "it quits");
    assert_eq!(calls(&s), [Begin, Stage, Install, Relaunch]);
}

#[tokio::test]
async fn an_automatic_update_installs_on_quit_and_never_restarts_by_itself() {
    use InstallerCall::{Begin, CleanUp, Install, Stage};
    let mut s = setup_with(auto(), None);
    let task = update(&mut s.app, UpdateMessage::Started);
    assert!(!settle(&mut s.app, task).await);
    assert_eq!(calls(&s), [CleanUp, Begin, Stage]);
    let task = s.app.update(Message::CloseRequested);
    assert!(settle(&mut s.app, task).await);
    assert_eq!(calls(&s), [CleanUp, Begin, Stage, Install]);
}

#[tokio::test]
async fn a_failed_install_does_not_stop_quitting() {
    let mut s = staged();
    let busy = (InstallerCall::Install, UpdateError::Busy);
    *s.installer.failing.lock().unwrap() = Some(busy);
    let task = s.app.update(Message::CloseRequested);
    assert!(settle(&mut s.app, task).await);
    assert_eq!(calls(&s), [InstallerCall::Install]);
}

#[tokio::test]
async fn quitting_stops_a_download() {
    let mut s = preparing();
    let State::Preparing { progress, .. } = s.app.updates.updater.state() else {
        panic!()
    };
    let progress = progress.clone();
    let task = s.app.update(Message::CloseRequested);
    assert!(progress.is_cancelled());
    assert!(settle(&mut s.app, task).await);
    assert!(calls(&s).is_empty(), "nothing to install");
}

#[tokio::test]
async fn a_cancel_just_after_staging_removes_what_is_staged() {
    let mut s = preparing();
    *s.installer.staged.lock().unwrap() = Some(new_version());
    let _ = update(&mut s.app, UpdateMessage::Cancel);
    let task = answer(&mut s.app, Response::UpdatePrepared(Ok(())));
    settle(&mut s.app, task).await;
    assert_eq!(calls(&s), [InstallerCall::CleanUp]);
    assert_strip(
        &s.app,
        "Datadam 99.0.0 is available",
        &["What's new", "Update", "Later"],
    );
}

/// Adapters with a bug: every call that does something panics.
#[derive(Default)]
struct Broken {
    staged: Option<Version>,
    /// Installing is the one thing that works.
    installs: bool,
}

impl ReleaseSource for Broken {
    fn ready(&self) -> Result<(), Blocked> {
        Ok(())
    }
    fn latest(&self) -> Result<Release, UpdateError> {
        panic!("latest")
    }
    fn fetch(&self, _: &Release, _: &Path, _: &Progress) -> Result<(), UpdateError> {
        panic!("fetch")
    }
}

impl Installer for Broken {
    fn ready(&self) -> Result<(), Blocked> {
        Ok(())
    }
    fn begin(&self, _: &Release) -> Result<PathBuf, UpdateError> {
        panic!("begin")
    }
    fn stage(&self, _: &Release) -> Result<(), UpdateError> {
        panic!("stage")
    }
    fn staged(&self) -> Option<Version> {
        self.staged
    }
    fn install(&self) -> Result<Version, UpdateError> {
        assert!(self.installs, "install");
        Ok(new_version())
    }
    fn relaunch(&self) -> Result<(), UpdateError> {
        panic!("relaunch")
    }
    fn clean_up(&self) {
        panic!("clean_up")
    }
}

/// Without an answer the strip and the menu would wait forever.
#[tokio::test]
async fn every_job_is_answered_even_when_it_panics() {
    let mut app = app_with(Ports {
        releases: Arc::new(Broken::default()),
        installer: Arc::new(Broken::default()),
        ..datadam_core::testing::ports()
    });
    app.motion.enabled = false;
    // Cleaning up, then the check.
    let task = update(&mut app, UpdateMessage::Started);
    settle(&mut app, task).await;
    assert!(matches!(app.updates.updater.state(), State::Idle));
    assert!(app.log.last().unwrap().contains("Could not check"));

    let _ = update(&mut app, UpdateMessage::CheckNow);
    let _ = answer(&mut app, Response::UpdateChecked(Ok(release())));
    let failed =
        "Updating failed: Something went wrong in Datadam. You can keep using this version.";
    assert!(!press(&mut app, "Update").await);
    assert_strip(&app, failed, &["Try again", "Later"]);

    let _ = update(&mut app, UpdateMessage::Update);
    let task = answer(&mut app, Response::UpdatePrepared(Ok(())));
    assert!(!settle(&mut app, task).await);
    assert_strip(&app, failed, &["Try again", "Later"]);

    let _ = update(&mut app, UpdateMessage::Update);
    let _ = answer(&mut app, Response::UpdatePrepared(Ok(())));
    let _ = answer(&mut app, Response::UpdateInstalled(Ok(new_version())));
    assert!(!press(&mut app, "Restart now").await);
    assert_strip(&app, failed, &["Restart now", "Later"]);
}

// Restarting

#[tokio::test]
async fn a_restart_installs_a_staged_version_first() {
    let mut s = staged();
    assert!(press(&mut s.app, "Restart now").await);
    assert_eq!(calls(&s), [InstallerCall::Install, InstallerCall::Relaunch]);
}

#[tokio::test]
async fn a_restart_with_an_open_transaction_asks_first() {
    let mut s = staged();
    let tab = open_transaction(&mut s.app);
    assert!(!press(&mut s.app, "Restart now").await);
    assert_eq!(s.app.confirm_discard, Some(PendingDiscard::Restart));
    assert!(shows(&s.app, "Restart Datadam?"));
    assert!(calls(&s).is_empty());

    let _ = s.app.update(Message::CancelDiscard);
    assert!(has_open_transaction(&s.app, tab));
    assert!(calls(&s).is_empty());

    assert!(!press(&mut s.app, "Restart now").await);
    assert!(press(&mut s.app, "Roll back and restart").await);
    assert_eq!(calls(&s), [InstallerCall::Install, InstallerCall::Relaunch]);
}

#[tokio::test]
async fn a_failed_install_or_relaunch_keeps_connections_and_transactions() {
    for (call, button) in [
        (InstallerCall::Install, "Try again"),
        // The new version is on disk: only opening it is left.
        (InstallerCall::Relaunch, "Restart now"),
    ] {
        let mut s = staged();
        let tab = open_transaction(&mut s.app);
        let conn = s.app.tab(tab).unwrap().conn;
        let error = UpdateError::Install("No permission".into());
        *s.installer.failing.lock().unwrap() = Some((call, error));
        assert!(!press(&mut s.app, "Restart now").await);
        assert!(
            !press(&mut s.app, "Roll back and restart").await,
            "{call:?}"
        );
        assert!(has_open_transaction(&s.app, tab));
        assert!(s.app.conns[&conn].is_connected());
        assert_strip(
            &s.app,
            "Updating failed: No permission. You can keep using this version.",
            &[button, "Later"],
        );
        assert!(s.app.log.last().unwrap().contains("No permission"));
    }
}

#[test]
fn a_transaction_opened_while_installing_is_asked_about() {
    let mut s = staged();
    let _ = update(&mut s.app, UpdateMessage::Restart);
    open_transaction(&mut s.app);
    let _ = answer(&mut s.app, Response::UpdateInstalled(Ok(new_version())));
    assert_eq!(s.app.confirm_discard, Some(PendingDiscard::Restart));
    assert!(!s.app.updates.relaunching);
    let _ = s.app.update(Message::ConfirmDiscard);
    assert!(s.app.updates.relaunching);
}

fn says_nothing_was_run(app: &App) -> bool {
    app.toasts.iter().any(|t| t.title == "Nothing was run")
}

/// Once the new version starts, this one can be gone at any moment.
#[test]
fn nothing_starts_to_run_while_the_new_version_starts() {
    let (mut s, tab) = with_sql("SELECT 1");
    let early = s.app.update(Message::Run { tab, script: true });
    let _ = update(&mut s.app, UpdateMessage::Restart);
    assert!(s.app.updates.relaunching);
    assert!(s.app.log.iter().any(|l| l.contains("Nothing was run")));
    for answer in crate::window::answers(early) {
        assert!(crate::window::answers(s.app.update(answer)).is_empty());
    }
    s.app.toasts.clear();
    let _ = crate::window::run_sql(&mut s.app, tab, true);
    assert!(says_nothing_was_run(&s.app));
    assert!(!s.app.tab(tab).unwrap().kind.is_busy());

    // It did not start, so this one goes on.
    let error = UpdateError::Install("No permission".into());
    let _ = answer(&mut s.app, Response::UpdateRelaunched(Err(error)));
    let _ = crate::window::run_sql(&mut s.app, tab, true);
    assert!(s.app.tab(tab).unwrap().kind.query().unwrap().running);
}

/// The question about the run was open already.
#[test]
fn a_run_that_is_agreed_to_while_the_new_version_starts_does_not_run() {
    let (mut s, tab) = with_sql("DELETE FROM t");
    let _ = crate::window::run_sql(&mut s.app, tab, true);
    assert!(s.app.confirm_run.is_some());
    let _ = update(&mut s.app, UpdateMessage::Restart);
    assert!(s.app.updates.relaunching);
    let _ = s.app.update(Message::ConfirmRun);
    assert!(!s.app.tab(tab).unwrap().kind.is_busy());
    assert!(says_nothing_was_run(&s.app));
}

/// Agreeing to lose one transaction says nothing about the next one.
#[test]
fn a_new_transaction_in_a_tab_that_was_agreed_to_is_asked_about() {
    let mut s = staged();
    let tab = open_transaction(&mut s.app);
    let _ = update(&mut s.app, UpdateMessage::Restart);
    let _ = s.app.update(Message::ConfirmDiscard);
    commit(&mut s.app, tab);
    write_in(&mut s.app, tab);
    let _ = answer(&mut s.app, Response::UpdateInstalled(Ok(new_version())));
    assert_eq!(s.app.confirm_discard, Some(PendingDiscard::Restart));
    assert!(!s.app.updates.relaunching);
}

/// Pressing Commit takes back that the transaction may be lost.
#[tokio::test]
async fn a_commit_that_still_runs_holds_back_the_restart() {
    let mut s = installed();
    let tab = open_transaction(&mut s.app);
    let _ = update(&mut s.app, UpdateMessage::Restart);
    let _ = s.app.update(Message::ConfirmDiscard);
    let _ = s.app.update(Message::EndTransaction { tab, commit: true });
    let task = answer(&mut s.app, Response::UpdateRelaunched(Ok(())));
    assert!(!settle(&mut s.app, task).await);
    assert_eq!(s.app.confirm_discard, Some(PendingDiscard::Quit));
}

/// The new version runs already, so all that is left is to quit this one.
#[tokio::test]
async fn a_transaction_opened_while_the_new_version_starts_is_asked_about() {
    let mut s = installed();
    let _ = update(&mut s.app, UpdateMessage::Restart);
    let tab = open_transaction(&mut s.app);
    let task = answer(&mut s.app, Response::UpdateRelaunched(Ok(())));
    assert!(!settle(&mut s.app, task).await);
    assert_eq!(s.app.confirm_discard, Some(PendingDiscard::Quit));

    // Keeping the transaction, and restarting later.
    let _ = s.app.update(Message::CancelDiscard);
    assert!(has_open_transaction(&s.app, tab));
    assert!(!press(&mut s.app, "Restart now").await);
    assert_eq!(s.app.confirm_discard, Some(PendingDiscard::Quit));
    assert!(press(&mut s.app, "Roll back and quit").await);
    assert!(calls(&s).is_empty(), "no second copy");
}

#[tokio::test]
async fn a_transaction_that_was_agreed_to_does_not_stop_the_restart() {
    let mut s = installed();
    open_transaction(&mut s.app);
    let _ = update(&mut s.app, UpdateMessage::Restart);
    let _ = s.app.update(Message::ConfirmDiscard);
    let task = answer(&mut s.app, Response::UpdateRelaunched(Ok(())));
    assert!(settle(&mut s.app, task).await);
}

/// Someone about to click "Roll back and close" must not hit another button.
#[tokio::test]
async fn an_open_question_is_not_replaced() {
    let mut s = staged();
    let _ = update(&mut s.app, UpdateMessage::Restart);
    let tab = open_transaction(&mut s.app);
    let _ = s.app.update(Message::Do(Action::CloseTab(tab)));
    let question = Some(PendingDiscard::CloseTab(tab));
    assert_eq!(s.app.confirm_discard, question);
    let _ = answer(&mut s.app, Response::UpdateInstalled(Ok(new_version())));
    assert_eq!(s.app.confirm_discard, question);
    assert!(!s.app.updates.relaunching);
    let _ = s.app.update(Message::CancelDiscard);
    assert!(shows(&s.app, "Restart now"));

    // The same once the new version runs.
    commit(&mut s.app, tab);
    let _ = update(&mut s.app, UpdateMessage::Restart);
    write_in(&mut s.app, tab);
    let _ = s.app.update(Message::Do(Action::CloseTab(tab)));
    let task = answer(&mut s.app, Response::UpdateRelaunched(Ok(())));
    assert!(!settle(&mut s.app, task).await);
    assert_eq!(s.app.confirm_discard, question);
}

#[tokio::test]
async fn a_second_restart_click_does_not_start_two_copies() {
    let mut s = installed();
    let first = update(&mut s.app, UpdateMessage::Restart);
    assert!(click(&s.app, "Restart now").is_empty());
    let second = update(&mut s.app, UpdateMessage::Restart);
    settle(&mut s.app, second).await;
    assert!(calls(&s).is_empty());
    assert!(settle(&mut s.app, first).await);
    assert_eq!(calls(&s), [InstallerCall::Relaunch]);
}

#[tokio::test]
async fn a_restart_waits_for_a_save() {
    let mut s = installed();
    let save = update(&mut s.app, UpdateMessage::SetCheck(false));
    let restart = update(&mut s.app, UpdateMessage::Restart);
    assert!(!settle(&mut s.app, restart).await);
    assert!(calls(&s).is_empty(), "the settings are not saved yet");
    assert!(click(&s.app, "Restart now").is_empty());
    assert!(settle(&mut s.app, save).await);
    assert_eq!(calls(&s), [InstallerCall::Relaunch]);
    assert!(!s.settings.saved.lock().unwrap().updates.check_updates);
}

fn asks_to_save(app: &App, before: PendingDiscard) -> bool {
    matches!(app.leave_question(), Some(LeaveQuestion::Unsaved { what, .. }) if *what == before)
}

/// An SQL tab with a saved query that has a change.
async fn with_query(s: &mut Setup) -> u64 {
    let conn = add_connection(&mut s.app, DriverKind::MariaDb);
    changed_query(&mut s.app, conn, "Orders", "SELECT 2").await
}

#[tokio::test]
async fn a_restart_asks_about_queries_and_then_about_transactions() {
    let mut s = staged();
    with_query(&mut s).await;
    open_transaction(&mut s.app);
    assert!(!press(&mut s.app, "Restart now").await);
    assert!(asks_to_save(&s.app, PendingDiscard::Restart));
    assert!(shows(&s.app, "Then Datadam restarts."));
    assert!(!press(&mut s.app, "Cancel").await);
    assert!(!s.app.modal_open() && calls(&s).is_empty());

    assert!(!press(&mut s.app, "Restart now").await);
    assert!(!press(&mut s.app, "Save").await);
    assert_eq!(s.app.confirm_discard, Some(PendingDiscard::Restart));
    assert!(calls(&s).is_empty());
    assert!(press(&mut s.app, "Roll back and restart").await);
    assert_eq!(calls(&s), [InstallerCall::Install, InstallerCall::Relaunch]);
}

/// The user agreed to lose what was there then, and not what came after it.
#[tokio::test]
async fn what_is_typed_while_the_new_version_starts_is_asked_about() {
    for typed in [false, true] {
        let mut s = staged();
        let tab = with_query(&mut s).await;
        let _ = update(&mut s.app, UpdateMessage::Restart);
        let _ = (s.app).update(Message::SavedQueries(SavedQueryMessage::DontSave));
        if typed {
            for action in retype("SELECT 3") {
                let _ = s.app.update(Message::Editor(tab, action));
            }
        }
        let _ = answer(&mut s.app, Response::UpdateInstalled(Ok(new_version())));
        assert_eq!(asks_to_save(&s.app, PendingDiscard::Restart), typed);
        assert_eq!(s.app.updates.relaunching, !typed);
        if typed {
            assert!(press(&mut s.app, "Save").await, "then it restarts");
            continue;
        }
        let task = answer(&mut s.app, Response::UpdateRelaunched(Ok(())));
        assert!(settle(&mut s.app, task).await);
    }
}

/// The new version runs already, so all that is left is to quit this one.
#[tokio::test]
async fn a_change_after_the_new_version_started_holds_back_the_quit() {
    let mut s = installed();
    let tab = with_query(&mut s).await;
    let _ = update(&mut s.app, UpdateMessage::Restart);
    let _ = (s.app).update(Message::SavedQueries(SavedQueryMessage::DontSave));
    for action in retype("SELECT 3") {
        let _ = s.app.update(Message::Editor(tab, action));
    }
    let task = answer(&mut s.app, Response::UpdateRelaunched(Ok(())));
    assert!(!settle(&mut s.app, task).await);
    assert!(asks_to_save(&s.app, PendingDiscard::Quit));
    assert!(press(&mut s.app, "Save").await);
}

#[tokio::test]
async fn a_restart_waits_for_a_first_save_and_stays_when_that_fails() {
    for fails in [true, false] {
        let mut s = installed();
        let tab = with_query(&mut s).await;
        let conn = s.app.tab(tab).unwrap().conn;
        for action in retype("SELECT 1") {
            let _ = s.app.update(Message::Editor(tab, action));
        }
        let new = Action::OpenSql {
            conn,
            database: None,
            sql: "SELECT 7".into(),
        };
        let _ = s.app.update(Message::Do(new));
        let naming = Message::SavedQueries;
        let _ = s.app.update(naming(SavedQueryMessage::SaveAs));
        let _ = (s.app).update(naming(SavedQueryMessage::Name("New".into())));
        if fails {
            *s.queries.error.lock().unwrap() = Some("No space left on device".into());
        }
        let save = s.app.update(naming(SavedQueryMessage::SaveName));
        let restart = update(&mut s.app, UpdateMessage::Restart);
        assert!(!settle(&mut s.app, restart).await);
        if !fails {
            // And this is asked about when the save is in.
            for action in retype("SELECT 2") {
                let _ = s.app.update(Message::Editor(tab, action));
            }
        }
        assert!(!settle(&mut s.app, save).await);
        assert!(calls(&s).is_empty() && !s.app.updates.relaunching);
        if fails {
            assert!(shows(&s.app, "Not saved: No space left on device"));
        } else {
            assert!(asks_to_save(&s.app, PendingDiscard::Restart));
            assert!(press(&mut s.app, "Save").await);
            assert_eq!(calls(&s), [InstallerCall::Relaunch]);
        }
    }
}

/// The user chose a file for a result.
fn export(app: &mut App) -> Task<Message> {
    let result = Arc::new(ResultSet::default());
    app.update(Message::ExportLoadedTo(Some(Box::new(LoadedExport {
        block: Block::all(&result),
        result,
        format: Format::Json,
        options: csv(),
        path: "t.json".into(),
        stop: Arc::default(),
    }))))
}

fn exported(s: &Setup) -> bool {
    !s.exports.saved.lock().unwrap().is_empty()
}

const FINISHING: &str = "Finishing export…";

#[tokio::test]
async fn a_restart_waits_for_an_export() {
    let mut s = installed();
    let writing = export(&mut s.app);
    assert!(!press(&mut s.app, "Restart now").await);
    assert!(calls(&s).is_empty() && shows(&s.app, FINISHING));
    // Nor does another one start meanwhile.
    let refused = export(&mut s.app);
    settle(&mut s.app, refused).await;
    assert!(!exported(&s));
    assert!(settle(&mut s.app, writing).await);
    assert!(exported(&s));
    assert_eq!(calls(&s), [InstallerCall::Relaunch]);
}

#[tokio::test]
async fn a_failed_export_gives_up_the_restart() {
    let mut s = installed();
    *s.exports.error.lock().unwrap() = Some(ExportError("disk full".into()));
    let writing = export(&mut s.app);
    assert!(!press(&mut s.app, "Restart now").await);
    assert!(!settle(&mut s.app, writing).await);
    assert!(calls(&s).is_empty() && !shows(&s.app, FINISHING));
    assert_eq!(s.app.toasts.last().unwrap().title, "Export failed");
    assert_strip(
        &s.app,
        "Datadam 99.0.0 is installed. Restart to use it.",
        &["Restart now", "Later"],
    );
    assert!(press(&mut s.app, "Restart now").await);
    assert_eq!(calls(&s), [InstallerCall::Relaunch]);
}

/// The quit takes the place of the restart, and is then given up too.
#[tokio::test]
async fn a_failed_export_after_a_restart_and_a_quit_leaves_both_to_choose() {
    let mut s = installed();
    *s.exports.error.lock().unwrap() = Some(ExportError("disk full".into()));
    let writing = export(&mut s.app);
    assert!(!press(&mut s.app, "Restart now").await);
    let quit = s.app.update(Message::CloseRequested);
    assert!(!settle(&mut s.app, quit).await);
    assert!(!settle(&mut s.app, writing).await);
    assert!(press(&mut s.app, "Restart now").await);
    assert_eq!(calls(&s), [InstallerCall::Relaunch]);
}

#[tokio::test]
async fn restarting_anyway_does_not_wait_for_an_export() {
    let mut s = installed();
    let writing = export(&mut s.app);
    assert!(!press(&mut s.app, "Restart now").await);
    assert!(press(&mut s.app, "Quit anyway").await);
    assert_eq!(calls(&s), [InstallerCall::Relaunch]);
    assert!(!settle(&mut s.app, writing).await);
    assert!(!exported(&s));
}

/// This version stays, so exports are waited for as before.
#[tokio::test]
async fn a_restart_that_fails_after_all_leaves_exports_as_they_were() {
    let mut s = installed();
    let error = UpdateError::Install("No permission".into());
    *s.installer.failing.lock().unwrap() = Some((InstallerCall::Relaunch, error));
    let stopped = export(&mut s.app);
    assert!(!press(&mut s.app, "Restart now").await);
    assert!(!press(&mut s.app, "Quit anyway").await);
    s.app.toasts.clear();
    assert!(!settle(&mut s.app, stopped).await);
    assert!(s.app.toasts.is_empty(), "it was stopped by the user");

    let writing = export(&mut s.app);
    let quit = s.app.update(Message::CloseRequested);
    assert!(!settle(&mut s.app, quit).await);
    assert!(shows(&s.app, FINISHING));
    assert!(settle(&mut s.app, writing).await);
    assert!(exported(&s));
}

/// Also when this version stayed by the time its answer comes.
#[tokio::test]
async fn an_export_of_all_rows_that_was_stopped_stays_stopped() {
    let (mut s, tab) = with_sql("SELECT 1");
    let _ = crate::window::run_sql(&mut s.app, tab, true);
    let cut = ResultSet {
        columns: vec![column_meta("id", "INT")],
        truncated: true,
        ..ResultSet::default()
    };
    let done = Response::QueryDone {
        tab,
        sql: script(Dialect::MySql, "SELECT 1"),
        result: Ok(vec![cut].into()),
        lost_session: false,
        in_transaction: Some(false),
        session_database: None,
    };
    let _ = answer(&mut s.app, done);
    let error = UpdateError::Install("No permission".into());
    *s.installer.failing.lock().unwrap() = Some((InstallerCall::Relaunch, error));
    // The worker is not connected, so it fails.
    let stopped = s.app.update(Message::ExportTo {
        tab,
        job: Some(Box::new(ExportJob {
            sql: script(Dialect::MySql, "SELECT 1"),
            database: None,
            format: Format::Csv,
            options: csv(),
            path: Some("t.csv".into()),
            line_break: true,
            written: Default::default(),
            stop: Default::default(),
        })),
    });
    assert!(!press(&mut s.app, "Restart now").await);
    assert!(!press(&mut s.app, "Quit anyway").await);
    s.app.toasts.clear();
    assert!(!settle(&mut s.app, stopped).await);
    assert!(s.app.toasts.is_empty(), "it was stopped by the user");
    let last = s.app.log.last().unwrap();
    assert!(last.starts_with("Export failed: "), "{last}");
}

/// A restart that waits, and then a quit that would lose a transaction.
#[tokio::test]
async fn the_question_to_quit_is_above_the_waiting() {
    let mut s = installed();
    let tab = open_transaction(&mut s.app);
    let _ = s.app.update(Message::EndTransaction { tab, commit: true });
    commit(&mut s.app, tab);
    let _writing = export(&mut s.app);
    assert!(!press(&mut s.app, "Restart now").await);
    // A script that still ran left it open.
    write_in(&mut s.app, tab);
    let _ = s.app.update(Message::CloseRequested);
    assert_eq!(s.app.confirm_discard, Some(PendingDiscard::Quit));
    let cancel = click(&s.app, "Cancel");
    assert!(matches!(cancel[..], [Message::CancelDiscard]), "{cancel:?}");
    let _ = s.app.update(Message::Escape);
    assert_eq!(s.app.confirm_discard, None);
    assert!(shows(&s.app, FINISHING));
}

/// Quitting while a restart waits for a save quits, and starts nothing.
#[tokio::test]
async fn quitting_takes_the_place_of_a_restart_that_waits() {
    let mut s = installed();
    let save = update(&mut s.app, UpdateMessage::SetCheck(false));
    let restart = update(&mut s.app, UpdateMessage::Restart);
    let quit = s.app.update(Message::CloseRequested);
    assert!(!settle(&mut s.app, restart).await);
    assert!(!settle(&mut s.app, quit).await);
    assert!(settle(&mut s.app, save).await);
    assert!(calls(&s).is_empty());
}

/// The restart was asked for first, but by now this Datadam only quits.
#[tokio::test]
async fn no_new_version_is_started_once_quitting() {
    let mut s = staged();
    let _install = update(&mut s.app, UpdateMessage::Restart);
    let quit = s.app.update(Message::CloseRequested);
    assert!(settle(&mut s.app, quit).await);
    let task = answer(&mut s.app, Response::UpdateInstalled(Ok(new_version())));
    assert!(!settle(&mut s.app, task).await);
    assert!(calls(&s).is_empty(), "{:?}", calls(&s));
}

#[tokio::test]
async fn a_new_version_that_starts_while_quitting_does_not_quit_twice() {
    let mut s = installed();
    let _relaunch = update(&mut s.app, UpdateMessage::Restart);
    let quit = s.app.update(Message::CloseRequested);
    let task = answer(&mut s.app, Response::UpdateRelaunched(Ok(())));
    assert!(!settle(&mut s.app, task).await);
    assert!(settle(&mut s.app, quit).await);
}

// Before the window opens

/// What `before_start` tells the app.
fn first_message(ports: &Ports) -> Option<UpdateMessage> {
    before_start(ports).map(UpdateMessage::from)
}

/// `before_start` with a staged version.
fn started_with_staged(failing: Option<InstallerCall>) -> (Option<UpdateMessage>, Setup) {
    let s = setup_with(auto(), None);
    *s.installer.staged.lock().unwrap() = Some(new_version());
    *s.installer.failing.lock().unwrap() =
        failing.map(|call| (call, UpdateError::Install("No permission".into())));
    (first_message(&s.ports), s)
}

#[test]
fn a_normal_start_opens_the_window() {
    let s = setup();
    assert!(matches!(
        first_message(&s.ports),
        Some(UpdateMessage::Started)
    ));
    assert!(calls(&s).is_empty());
}

#[test]
fn a_start_with_a_staged_version_installs_it_and_starts_that() {
    let (first, s) = started_with_staged(None);
    assert!(first.is_none(), "this process stops");
    assert_eq!(calls(&s), [InstallerCall::Install, InstallerCall::Relaunch]);
}

#[tokio::test]
async fn a_staged_version_that_does_not_install_is_reported() {
    let (first, mut s) = started_with_staged(Some(InstallerCall::Install));
    let first = first.expect("this version goes on");
    assert!(matches!(first, UpdateMessage::StartFailed(_)));
    let task = update(&mut s.app, first);
    let toast = s.app.toasts.last().unwrap();
    assert_eq!(toast.title, "Could not install the update");
    assert_eq!(toast.body, "No permission");
    // The rest of the start goes on as usual.
    settle(&mut s.app, task).await;
    assert!(!s.releases.fetched.lock().unwrap().is_empty());
}

/// Otherwise a damaged folder could keep Datadam from ever opening.
#[test]
fn a_panic_at_the_start_does_not_stop_datadam_from_opening() {
    let mut s = setup_with(auto(), None);
    s.ports.installer = Arc::new(Broken {
        staged: Some(new_version()),
        installs: false,
    });
    let first = first_message(&s.ports).expect("this version goes on");
    assert!(matches!(first, UpdateMessage::StartFailed(_)));
    let _ = update(&mut s.app, first);
    let toast = s.app.toasts.last().unwrap();
    assert_eq!(toast.title, "Could not install the update");
    assert_eq!(toast.body, "Something went wrong in Datadam");

    s.ports.installer = Arc::new(Broken {
        staged: Some(new_version()),
        installs: true,
    });
    let first = first_message(&s.ports).expect("this version goes on");
    assert!(matches!(first, UpdateMessage::NotRelaunched(..)));
}

#[tokio::test]
async fn a_new_version_that_does_not_start_keeps_the_old_one_on_disk() {
    let (first, mut s) = started_with_staged(Some(InstallerCall::Relaunch));
    let first = first.expect("this version goes on");
    assert!(matches!(&first, UpdateMessage::NotRelaunched(v, _) if *v == new_version()));
    let task = update(&mut s.app, first);
    settle(&mut s.app, task).await;
    assert_strip(
        &s.app,
        "Updating failed: No permission. You can keep using this version.",
        &["Restart now", "Later"],
    );
    assert!(s.app.log.last().unwrap().contains("No permission"));
    // Not by a check either: it could bring an older version.
    let task = update(&mut s.app, UpdateMessage::CheckNow);
    settle(&mut s.app, task).await;
    assert!(!calls(&s).contains(&InstallerCall::CleanUp));
    assert!(s.releases.fetched.lock().unwrap().is_empty());

    *s.installer.failing.lock().unwrap() = None;
    assert!(press(&mut s.app, "Restart now").await);
    assert_eq!(calls(&s).last(), Some(&InstallerCall::Relaunch));
}
