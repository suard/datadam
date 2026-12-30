//! The questions before something that loses or changes data: how they look,
//! and how they work with the keyboard.

mod window;

use datadam::app::{Action, App, Message, PendingDiscard, TabKind};
use datadam::ui::connection_dialog::DialogMessage;
use datadam::worker::Response;
use datadam_core::domain::{
    ConnId, ConnectionConfig, ConnectionMode, Dialect, DriverKind, ServerInfo,
};
use datadam_core::testing::script;
use iced::keyboard::key::Named;
use iced::keyboard::{self, Modifiers};
use iced::{Event, Rectangle, Theme};
use iced_test::simulator::{press_key, typewrite};
use window::{Window, app_with};

const SIZE: (f32, f32) = (1280.0, 800.0);

/// A connected app, and its connection.
fn connected(name: &str) -> (App, ConnId) {
    let mut app = app_with(datadam_core::testing::ports());
    app.motion.enabled = false;
    let mut connection = ConnectionConfig::new(DriverKind::MariaDb);
    connection.name = name.into();
    connection.password = "secret".into();
    let id = connection.id;
    app.config.upsert(connection);
    let info = ServerInfo {
        version: "11.4.5-MariaDB".into(),
        flavor: DriverKind::MariaDb,
    };
    let _ = app.update(Message::Worker(Response::Connected(id, Ok(info))));
    (app, id)
}

/// Opens a SQL tab with a transaction in it.
fn open_transaction(app: &mut App, conn: ConnId) -> u64 {
    let sql = "UPDATE t SET a = 1 WHERE id = 1";
    let _ = app.update(Message::Do(Action::OpenSql {
        conn,
        database: None,
        sql: sql.into(),
    }));
    let tab = app.active_tab.unwrap();
    let _ = window::run_sql(app, tab, true);
    finish(app, tab, sql, true);
    tab
}

/// The server's answer to a run.
fn finish(app: &mut App, tab: u64, sql: &str, in_transaction: bool) {
    let _ = app.update(Message::Worker(Response::QueryDone {
        tab,
        sql: script(Dialect::MySql, sql),
        result: Ok(vec![]),
        lost_session: false,
        in_transaction: Some(in_transaction),
        session_database: None,
        goes_on: true,
    }));
}

/// The contrast between a text and what is behind it, as it is drawn.
fn contrast(window: &mut Window, theme: &Theme, label: &str) -> f32 {
    let mut bounds = window.bounds(label).expect("the text");
    // Not the ⚠ in front of it, which can be a picture.
    bounds.x += 24.0;
    bounds.width -= 24.0;
    let mut pixels = window.pixels(theme, 3.0).part(bounds);
    pixels.sort_unstable();
    let behind = *pixels
        .chunk_by(|a, b| a == b)
        .max_by_key(|same| same.len())
        .and_then(|same| same.first())
        .unwrap();
    let color = |[r, g, b]: [u8; 3]| iced::Color::from_rgb8(r, g, b);
    let pixels = pixels.into_iter();
    pixels
        .map(|pixel| color(pixel).relative_contrast(color(behind)))
        .fold(0.0, f32::max)
}

#[test]
fn an_orange_warning_is_readable() {
    let (mut discard, conn) = connected("Shop");
    open_transaction(&mut discard, conn);
    let _ = discard.update(Message::Do(Action::Disconnect(conn)));

    let (mut run, conn) = connected("Shop");
    let mut cautious = run.config.get(conn).unwrap().clone();
    cautious.mode = ConnectionMode::Cautious;
    run.config.upsert(cautious);
    let sql = "UPDATE t SET a = 1";
    let _ = run.update(Message::Do(Action::OpenSql {
        conn,
        database: None,
        sql: sql.into(),
    }));
    let tab = run.active_tab.unwrap();
    let _ = window::run_sql(&mut run, tab, true);

    for (app, warning) in [
        (
            discard,
            "⚠ A transaction is still open. Its changes are lost unless you commit first.",
        ),
        (run, "⚠ You are about to change data."),
    ] {
        let mut window = Window::new(app, SIZE);
        for theme in [Theme::Light, Theme::Dark] {
            let contrast = contrast(&mut window, &theme, warning);
            assert!(contrast >= 4.5, "{warning} in {theme}: {contrast}");
        }
    }
}

/// A window with an open transaction and this question about it.
fn asking(name: &str, what: fn(ConnId, u64) -> PendingDiscard) -> Window {
    let (mut app, conn) = connected(name);
    let tab = open_transaction(&mut app, conn);
    let what = what(conn, tab);
    let ask = match what {
        PendingDiscard::CloseTab(tab) => Message::Do(Action::CloseTab(tab)),
        PendingDiscard::Disconnect(id) => Message::Do(Action::Disconnect(id)),
        PendingDiscard::Delete(id) => Message::Do(Action::DeleteConnection(id)),
        PendingDiscard::Save(id) => {
            let _ = app.update(Message::Do(Action::EditConnection(id)));
            let _ = app.update(Message::Dialog(DialogMessage::Host("db2".into())));
            Message::Dialog(DialogMessage::Save)
        }
        PendingDiscard::Quit => Message::CloseRequested,
        PendingDiscard::Restart => {
            // Only an update that waits asks this one.
            app.confirm_discard = Some(what);
            return Window::new(app, SIZE);
        }
    };
    let _ = app.update(ask);
    assert_eq!(app.confirm_discard, Some(what));
    Window::new(app, SIZE)
}

/// Every question, and what its button says with and without a transaction.
type Question = (
    fn(ConnId, u64) -> PendingDiscard,
    &'static str,
    &'static str,
);
const QUESTIONS: [Question; 6] = [
    (
        |_, tab| PendingDiscard::CloseTab(tab),
        "Roll back and close",
        "Close",
    ),
    (
        |id, _| PendingDiscard::Disconnect(id),
        "Roll back and disconnect",
        "Disconnect",
    ),
    (
        |id, _| PendingDiscard::Delete(id),
        "Roll back and delete",
        "Delete",
    ),
    (
        |id, _| PendingDiscard::Save(id),
        "Roll back and save",
        "Save",
    ),
    (|_, _| PendingDiscard::Quit, "Roll back and quit", "Quit"),
    (
        |_, _| PendingDiscard::Restart,
        "Roll back and restart",
        "Restart",
    ),
];

fn shift_tab(window: &mut Window) {
    let mut event = press_key(Named::Tab, None);
    if let Event::Keyboard(keyboard::Event::KeyPressed { modifiers, .. }) = &mut event {
        *modifiers = Modifiers::SHIFT;
    }
    window.send(vec![event]);
}

/// What the keys chose: `Some(true)` for going ahead.
fn chosen(window: &mut Window, keys: &[Named]) -> Option<bool> {
    let before = window.sent.len();
    for key in keys {
        window.key(*key);
    }
    window.sent[before..]
        .iter()
        .find_map(|message| match message {
            Message::ConfirmDiscard => Some(true),
            Message::CancelDiscard => Some(false),
            _ => None,
        })
}

#[test]
fn enter_and_space_cancel_until_tab_moves_the_focus() {
    use Named::{ArrowLeft, Enter, Space, Tab};
    for (what, action, _) in QUESTIONS {
        for (keys, agrees) in [
            (&[Enter][..], false),
            (&[Space], false),
            (&[Tab, Enter], true),
            (&[Tab, Space], true),
            (&[ArrowLeft, Enter], true),
            (&[Tab, Tab, Enter], false),
        ] {
            let mut window = asking("Shop", what);
            assert!(window.shows(action));
            assert_eq!(
                chosen(&mut window, keys),
                Some(agrees),
                "{action}: {keys:?}"
            );
            assert!(window.app.confirm_discard.is_none());
        }
        let mut window = asking("Shop", what);
        shift_tab(&mut window);
        assert_eq!(chosen(&mut window, &[Enter]), Some(true), "{action}");
    }
}

#[test]
fn another_question_starts_on_cancel_again() {
    let mut window = asking("Shop", |id, _| PendingDiscard::Delete(id));
    window.key(Named::Tab);
    let _ = window.app.update(Message::QuitRequested(None));
    assert_eq!(window.app.confirm_discard, Some(PendingDiscard::Quit));
    assert_eq!(chosen(&mut window, &[Named::Enter]), Some(false));
}

#[test]
fn holding_enter_in_the_form_does_not_answer_the_question() {
    let mut window = asking("Shop", |id, _| PendingDiscard::Save(id));
    let mut held = press_key(Named::Enter, None);
    if let Event::Keyboard(keyboard::Event::KeyPressed { repeat, .. }) = &mut held {
        *repeat = true;
    }
    window.send(vec![held]);
    assert!(window.app.confirm_discard.is_some());
}

#[test]
fn keys_do_not_reach_what_is_below_the_question() {
    let (mut app, conn) = connected("Shop");
    let tab = open_transaction(&mut app, conn);
    let mut window = Window::new(app, SIZE);
    let sql = |window: &Window| match &window.app.tab(tab).unwrap().kind {
        TabKind::Sql(s) => s.editor.text(),
        _ => unreachable!(),
    };
    // The SQL editor has the focus, and types.
    window.click_at(iced::Point::new(700.0, 200.0));
    window.send(typewrite("x").collect());
    let typed = sql(&window);
    assert!(typed.contains('x'), "{typed}");
    let _ = window.app.update(Message::Do(Action::Disconnect(conn)));
    window.send(typewrite("yz").collect());
    for key in [
        Named::Tab,
        Named::ArrowDown,
        Named::Backspace,
        Named::Delete,
    ] {
        window.key(key);
    }
    assert_eq!(sql(&window), typed);

    // The form, with the focus in the name.
    let _ = window.app.update(Message::CancelDiscard);
    let _ = window.app.update(Message::Do(Action::EditConnection(conn)));
    let label = window.bounds("Name").expect("the field").center();
    window.click_at(label + iced::Vector::new(200.0, 0.0));
    window.key(Named::End);
    window.send(typewrite("2").collect());
    let _ = window
        .app
        .update(Message::Dialog(DialogMessage::Host("db2".into())));
    let _ = window.app.update(Message::Dialog(DialogMessage::Save));
    assert!(window.app.confirm_discard.is_some());
    window.send(typewrite("yz").collect());
    window.key(Named::Tab);
    let form = |window: &Window| window.app.dialog.as_ref().unwrap().cfg.name.clone();
    assert_eq!(form(&window), "Shop2");
    // Back in the form, its field still has the focus.
    let _ = window.app.update(Message::CancelDiscard);
    window.send(typewrite("3").collect());
    assert_eq!(form(&window), "Shop23");
}

#[test]
fn without_a_transaction_any_more_there_is_no_warning() {
    for (what, action, plain) in QUESTIONS {
        let mut window = asking("Shop", what);
        window.key(Named::Tab);
        let tab = window.app.active_tab.unwrap();
        // The answer to a Commit that was sent just before the question.
        finish(&mut window.app, tab, "COMMIT", false);
        assert!(window.app.confirm_discard.is_some());
        let texts = window.texts();
        for text in &texts {
            assert!(!text.contains("still open"), "{action}: {text}");
            assert!(!text.starts_with("SQL · Shop ·"), "{action}: {text}");
        }
        assert!(!window.shows(action) && window.shows(plain), "{texts:?}");
        // The focus stays where it was.
        assert_eq!(chosen(&mut window, &[Named::Enter]), Some(true), "{action}");
    }
}

#[test]
fn a_very_long_name_breaks_inside_the_question() {
    let name = "x".repeat(175);
    for (what, action, _) in QUESTIONS {
        let mut window = asking(&name, what);
        let button = window.bounds(action).expect("the button");
        // Next to the box, which is 560 wide, and its shadow.
        let next_to = Rectangle {
            x: SIZE.0 / 2.0 + 280.0 + 24.0,
            y: button.y - 150.0,
            width: 200.0,
            height: 140.0,
        };
        // Lines across are fine: the border of a pane below.
        let pixels = window.pixels(&Theme::Light, 1.0).part(next_to);
        for row in pixels.chunks(next_to.width as usize) {
            assert!(row.iter().all(|p| *p == row[0]), "{action}");
        }
    }
}
