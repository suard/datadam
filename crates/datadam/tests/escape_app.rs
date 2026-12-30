//! Escape closes the window that is on top, and only that one. After the
//! question for a password the keyboard goes to what was below it.

mod window;

use std::time::Instant;

use datadam::app::{Action, App, Menu, Message, PendingDiscard, PendingRun};
use datadam::ui::connection_dialog::DialogMessage;
use datadam::ui::fk_peek::FkPeek;
use datadam::ui::row_editor::{Mode, RowEditor, RowEditorMessage, Status};
use datadam::worker::{NoPassword, Response};
use datadam_core::domain::{Cell, ColumnInfo, ColumnMeta, ResultSet, RowKey};
use datadam_core::domain::{ConnId, ConnectionConfig, Dialect, DriverKind};
use iced::{Event, Point, keyboard};
use iced_test::simulator::typewrite;
use window::{Window, app_with};

const SIZE: (f32, f32) = (1280.0, 800.0);

/// Every window that can lie on another one, by a text that only it has.
const WINDOWS: [&str; 10] = [
    "Edit connection",
    "Add row",
    "Pick a date and time",
    "Export",
    "Password for Shop",
    "Change data?",
    "Delete row?",
    "shop.customers",
    "Check for updates…",
    "Quit Datadam?",
];

/// An app with the connection Shop, and a SQL tab of it with a row.
fn app() -> (App, ConnId, u64) {
    let mut app = app_with(datadam_core::testing::ports());
    app.motion.enabled = false;
    let mut shop = ConnectionConfig::new(DriverKind::MariaDb);
    shop.name = "Shop".into();
    let conn = shop.id;
    app.config.upsert(shop);
    let _ = app.update(Message::Do(Action::OpenSql {
        conn,
        database: None,
        sql: String::new(),
    }));
    let tab = app.active_tab.unwrap();
    let rows = ResultSet {
        columns: vec![ColumnMeta {
            name: "id".into(),
            type_name: "INT".into(),
            origin: None,
        }],
        rows: vec![vec![Cell::Text("1".into())]],
        ..ResultSet::default()
    };
    let _ = app.update(Message::Worker(Response::QueryDone {
        tab,
        sql: "SELECT 1".into(),
        result: Ok(vec![rows]),
        lost_session: false,
        in_transaction: None,
        session_database: None,
    }));
    (app, conn, tab)
}

fn no_password(conn: ConnId) -> Message {
    Message::Worker(Response::NeedPassword(conn, NoPassword::NotFound))
}

fn add_row() -> RowEditor {
    let column = ColumnInfo {
        name: "placed_at".into(),
        column_type: "datetime".into(),
        nullable: true,
        key: String::new(),
        default: None,
        extra: String::new(),
        comment: String::new(),
    };
    let (database, table) = ("shop".into(), "orders".into());
    let mode = Mode::Insert { from: None };
    RowEditor::new(1, database, table, Dialect::MySql, &[column], mode)
}

fn delete_row(tab: u64) -> Option<(u64, RowKey, Instant)> {
    let key = RowKey(vec![("id".into(), "1".into())]);
    Some((tab, key, Instant::now()))
}

/// The windows that are open, the one on top last.
fn open(app: App) -> (App, Vec<&'static str>) {
    let window = Window::new(app, SIZE);
    let texts = window.texts();
    let mut open: Vec<(usize, &str)> = WINDOWS
        .into_iter()
        .filter_map(|title| Some((texts.iter().rposition(|t| t == title)?, title)))
        .collect();
    open.sort_unstable();
    (
        window.app,
        open.into_iter().map(|(_, title)| title).collect(),
    )
}

/// With every window open at once, each Escape closes the one that is drawn
/// on top of the others.
#[test]
fn escape_closes_what_is_drawn_on_top() {
    let (mut app, conn, tab) = app();
    let _ = app.update(Message::Do(Action::EditConnection(conn)));
    app.row_editor = Some(add_row());
    let _ = app.update(Message::RowEditor(RowEditorMessage::OpenPicker(0)));
    let _ = app.update(Message::OpenExport(tab));
    let _ = app.update(no_password(conn));
    app.confirm_run = Some(PendingRun {
        tab,
        conn,
        database: None,
        sql: "UPDATE t SET a = 1 WHERE id = 1".into(),
        writes: vec!["UPDATE t SET a = 1 WHERE id = 1".into()],
        unbounded: vec![],
        asked: Instant::now(),
    });
    app.confirm_delete = delete_row(tab);
    let key = RowKey(vec![("id".into(), "7".into())]);
    let (peek, _) = FkPeek::open(conn, Point::ORIGIN, "shop".into(), "customers".into(), key);
    app.fk_peek = Some(peek);
    let _ = app.update(Message::ShowMenuAt(Menu::Help, Point::ORIGIN));
    app.confirm_discard = Some(PendingDiscard::Quit);

    let (mut app, mut windows) = open(app);
    assert_eq!(windows.len(), WINDOWS.len(), "{windows:?}");
    while let Some(top) = windows.pop() {
        let _ = app.update(Message::Escape);
        let left;
        (app, left) = open(app);
        assert_eq!(left, windows, "Escape with {top} on top");
    }
}

/// A window that is busy does not close, and neither does one below it.
#[test]
fn escape_does_not_reach_below_a_busy_window() {
    let (mut app, conn, tab) = app();
    let _ = app.update(Message::Do(Action::EditConnection(conn)));
    app.confirm_delete = delete_row(tab);
    app.deleting = true;
    let _ = app.update(Message::Escape);
    assert!(app.confirm_delete.is_some() && app.dialog.is_some());

    app.confirm_delete = None;
    app.deleting = false;
    let mut editor = add_row();
    editor.status = Status::Saving;
    app.row_editor = Some(editor);
    let _ = app.update(Message::Escape);
    assert!(app.row_editor.is_some() && app.dialog.is_some());
}

fn type_text(window: &mut Window, text: &str) {
    let keys: Vec<Event> = typewrite(text).collect();
    assert!(matches!(
        keys[0],
        Event::Keyboard(keyboard::Event::KeyPressed { .. })
    ));
    window.send(keys);
}

#[tokio::test]
#[allow(clippy::disallowed_methods, reason = "the test's own runtime")]
async fn escape_goes_back_from_the_question_to_the_settings() {
    // With the button of the question it is the same.
    for button in [None, Some("Cancel")] {
        let (app, conn, _) = app();
        let mut window = Window::new(app, SIZE);
        window
            .update(Message::Do(Action::EditConnection(conn)))
            .await;
        let host = DialogMessage::Host("db2.example".into());
        window.update(Message::Dialog(host)).await;
        window.update(no_password(conn)).await;
        type_text(&mut window, "se");
        let question = window.app.password_prompt.as_ref();
        assert_eq!(question.expect("the question").input, "se");

        window
            .update(match button {
                None => Message::Escape,
                Some(_) => Message::PromptCancel,
            })
            .await;
        assert!(window.app.password_prompt.is_none(), "{button:?}");
        type_text(&mut window, "!");
        let form = &window.app.dialog.as_ref().expect("the settings").cfg;
        assert_eq!(
            (form.name.as_str(), form.host.as_str()),
            ("Shop!", "db2.example")
        );

        window.update(Message::Escape).await;
        assert!(window.app.dialog.is_none());
    }
}

#[tokio::test]
#[allow(clippy::disallowed_methods, reason = "the test's own runtime")]
async fn the_sql_editor_gets_the_keyboard_back_after_the_question() {
    for submit in [false, true] {
        let (app, conn, tab) = app();
        let mut window = Window::new(app, SIZE);
        // From the navigator to the editor.
        let tab_key = Message::NavKey {
            key: keyboard::key::Named::Tab,
            shift: false,
        };
        window.update(tab_key).await;
        type_text(&mut window, "a");
        window.update(no_password(conn)).await;
        type_text(&mut window, "secret");
        window
            .update(if submit {
                Message::PromptSubmit
            } else {
                Message::Escape
            })
            .await;
        type_text(&mut window, "b");
        let tab = window.app.tab(tab).unwrap();
        let datadam::app::TabKind::Sql(sql) = &tab.kind else {
            panic!("a SQL tab");
        };
        assert_eq!(sql.editor.text().trim_end(), "ab", "submit: {submit}");
    }
}
