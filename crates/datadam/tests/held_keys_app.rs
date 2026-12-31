//! A key that is held down: it goes on moving and editing, but does an action
//! only once.

use std::sync::Arc;

use datadam::app::{Action, Message, TabKind};
use datadam::ui::date_picker::PickerMessage;
use datadam::ui::row_editor::{Mode, RowEditor, RowEditorMessage, Status};
use datadam::worker::Response;
use datadam_core::domain::{
    Cell, ColumnInfo, ColumnMeta, ConnectionConfig, Dialect, DriverKind, ResultSet, ServerInfo,
};
use datadam_core::testing::script;
use iced::keyboard::key::Named;
use iced::keyboard::{self, Key, Modifiers, key};
use iced::widget::text_editor::{Action as Edits, Edit};
use iced::{Event, Point};

mod window;
use window::{Window, app_with};

fn connection(app: &mut datadam::app::App) -> datadam_core::domain::ConnId {
    let mut c = ConnectionConfig::new(DriverKind::MySql);
    c.password = "secret".into();
    let conn = c.id;
    app.config.upsert(c);
    let info = ServerInfo {
        version: "8".into(),
        flavor: DriverKind::MySql,
    };
    let _ = app.update(Message::Worker(Response::Connected(conn, Ok(info))));
    conn
}

fn sql_window(sql: &str) -> (Window, u64) {
    let mut app = app_with(datadam_core::testing::ports());
    let conn = connection(&mut app);
    let _ = app.update(Message::Do(Action::OpenSql {
        conn,
        database: None,
        sql: sql.into(),
    }));
    let tab = app.active_tab.unwrap();
    let mut window = Window::new(app, (1300.0, 800.0));
    window.click_at(Point::new(900.0, 200.0));
    (window, tab)
}

fn data_window() -> (Window, u64) {
    let mut app = app_with(datadam_core::testing::ports());
    let conn = connection(&mut app);
    let _ = app.update(Message::Do(Action::OpenData {
        conn,
        database: "shop".into(),
        table: "orders".into(),
    }));
    let tab = app.active_tab.unwrap();
    let column = ColumnMeta {
        name: "id".into(),
        type_name: "INT".into(),
        origin: None,
    };
    let _ = app.update(Message::Worker(Response::QueryDone {
        tab,
        sql: script(Dialect::MySql, "SELECT * FROM `shop`.`orders` LIMIT 200"),
        result: Ok(vec![ResultSet {
            columns: vec![column],
            rows: vec![vec![Cell::Text("7".into())]; 3].into(),
            ..ResultSet::default()
        }]
        .into()),
        lost_session: false,
        in_transaction: None,
        session_database: None,
    }));
    (Window::new(app, (1300.0, 700.0)), tab)
}

fn row_window(name: &str, column_type: &str, value: &str) -> Window {
    let mut app = app_with(datadam_core::testing::ports());
    app.motion.enabled = false;
    let column = ColumnInfo {
        name: name.into(),
        column_type: column_type.into(),
        nullable: true,
        key: String::new(),
        default: None,
        extra: String::new(),
        comment: String::new(),
    };
    app.row_editor = Some(RowEditor::new(
        1,
        "shop".into(),
        "orders".into(),
        Dialect::MySql,
        &[column],
        Mode::Edit(datadam_core::domain::RowKey(vec![(
            "id".into(),
            "7".into(),
        )])),
    ));
    let mut window = Window::new(app, (1280.0, 800.0));
    window.tell(Message::Worker(Response::RowFetched {
        number: 0,
        result: Ok(vec![Cell::Text(value.into())]),
    }));
    window.fill_up();
    window
}

/// A key as the keyboard repeats it while it is held down.
fn hold(window: &mut Window, key: Key, code: key::Code, modifiers: Modifiers, text: Option<&str>) {
    let event = Event::Keyboard(keyboard::Event::KeyPressed {
        modified_key: key.clone(),
        key,
        physical_key: key::Physical::Code(code),
        location: keyboard::Location::Standard,
        modifiers,
        text: text.map(Into::into),
        repeat: true,
    });
    window.send(vec![event.clone(), event]);
}

fn hold_enter(window: &mut Window, modifiers: Modifiers) {
    let key = Key::Named(Named::Enter);
    hold(window, key, key::Code::Enter, modifiers, Some("\r"));
}

fn hold_letter(window: &mut Window, letter: &str, code: key::Code) {
    let key = Key::Character(letter.into());
    hold(window, key, code, Modifiers::COMMAND, None);
}

fn sql_of(window: &Window, tab: u64) -> String {
    match &window.app.tab(tab).unwrap().kind {
        TabKind::Sql(s) => s.editor.text(),
        _ => panic!("not a SQL tab"),
    }
}

fn runs(window: &Window) -> usize {
    let runs = |m: &&Message| matches!(m, Message::Run { .. });
    window.sent.iter().filter(runs).count()
}

#[test]
fn holding_ctrl_enter_runs_once() {
    for modifiers in [Modifiers::COMMAND, Modifiers::COMMAND | Modifiers::SHIFT] {
        let (mut window, tab) = sql_window("SELECT 1");
        hold_enter(&mut window, modifiers);
        assert_eq!(runs(&window), 0, "{modifiers:?}");
        assert_eq!(sql_of(&window, tab), "SELECT 1", "and it types nothing");
    }
}

#[test]
fn editing_goes_on_while_a_key_is_held() {
    let (mut window, tab) = sql_window("");
    hold_enter(&mut window, Modifiers::empty());
    assert_eq!(sql_of(&window, tab), "\n\n");
    let x = Key::Character("x".into());
    hold(
        &mut window,
        x,
        key::Code::KeyX,
        Modifiers::empty(),
        Some("x"),
    );
    assert_eq!(sql_of(&window, tab), "\n\nxx");
    let backspace = Key::Named(Named::Backspace);
    let code = key::Code::Backspace;
    hold(&mut window, backspace, code, Modifiers::empty(), None);
    assert_eq!(sql_of(&window, tab), "\n\n");
    window.clipboard = Some("ab".into());
    hold_letter(&mut window, "v", key::Code::KeyV);
    assert_eq!(sql_of(&window, tab), "\n\nabab");
    hold_letter(&mut window, "z", key::Code::KeyZ);
    assert_eq!(sql_of(&window, tab), "\n\n", "undone twice");
}

#[test]
fn holding_ctrl_c_or_x_in_an_editor_copies_once() {
    for (letter, code) in [("c", key::Code::KeyC), ("x", key::Code::KeyX)] {
        let (mut window, tab) = sql_window("SELECT 1");
        window.tell(Message::Editor(tab, Edits::SelectAll));
        window.clipboard = Some("before".into());
        hold_letter(&mut window, letter, code);
        assert_eq!(window.clipboard.as_deref(), Some("before"), "{letter}");
        assert_eq!(sql_of(&window, tab), "SELECT 1", "{letter}");
    }
}

#[test]
fn holding_enter_in_a_field_loads_the_rows_once() {
    for field in ["WHERE", "Limit"] {
        let (mut window, tab) = data_window();
        window.click("WHERE");
        if field == "Limit" {
            let limit = window.visible("Limit").unwrap();
            window.click_at(Point::new(limit.x + limit.width + 20.0, limit.center_y()));
            let nine = Key::Character("9".into());
            hold(
                &mut window,
                nine,
                key::Code::Digit9,
                Modifiers::empty(),
                Some("9"),
            );
        } else {
            let paste = Edits::Edit(Edit::Paste(Arc::new("id = 1".into())));
            window.tell(Message::Clause {
                tab,
                clause: datadam::app::Clause::Where,
                edit: datadam::app::ClauseEdit::Do(paste),
            });
        }
        let before = window.sent.len();
        hold_enter(&mut window, Modifiers::empty());
        assert_eq!(
            window.sent.len(),
            before,
            "{field}: {:?}",
            &window.sent[before..]
        );
        window.key(Named::Enter);
        assert_eq!(
            window.sent.len(),
            before + 1,
            "{field}: the first press does"
        );
    }
}

#[test]
fn holding_enter_saves_a_row_once() {
    let long = "v".repeat(5_000);
    for value in ["v", long.as_str()] {
        let mut window = row_window("name", "varchar(20000)", value);
        let label = window.visible("name").unwrap();
        window.click_at(label.center() + iced::Vector::new(200.0, 8.0));
        window.send(iced_test::simulator::typewrite("x").collect());
        for modifiers in [Modifiers::empty(), Modifiers::SHIFT] {
            hold_enter(&mut window, modifiers);
        }
        let editor = window.app.row_editor.as_ref().unwrap();
        assert!(!matches!(editor.status, Status::Saving), "{}", value.len());
        assert!(editor.edit().is_some(), "the click was in the field");
        window.key(Named::Enter);
        let editor = window.app.row_editor.as_ref().unwrap();
        assert!(matches!(editor.status, Status::Saving));
    }
}

#[test]
fn enter_held_in_a_text_of_more_lines_goes_on() {
    let mut window = row_window("body", "longtext", "a");
    let label = window.visible("body").unwrap();
    window.click_at(label.center() + iced::Vector::new(200.0, 8.0));
    hold_enter(&mut window, Modifiers::empty());
    let edit = format!("{:?}", window.app.row_editor.as_ref().unwrap().edit());
    assert_eq!(edit.matches(r"\n").count(), 2, "{edit}");
}

#[test]
fn holding_enter_does_not_take_a_picked_time() {
    let mut window = row_window("at", "time", "10:11:12");
    window.tell(Message::RowEditor(RowEditorMessage::OpenPicker(0)));
    let colon = window.visible(":").expect("the picker");
    // In the field for the hour, left of the colon.
    window.click_at(Point::new(colon.x - 20.0, colon.center_y()));
    let done = |m: &Message| {
        let done = RowEditorMessage::Picker(PickerMessage::Done);
        format!("{m:?}") == format!("{:?}", Message::RowEditor(done))
    };
    hold_enter(&mut window, Modifiers::empty());
    assert!(!window.sent.iter().any(done));
    window.key(Named::Enter);
    assert!(window.sent.iter().any(done), "the first press does");
}

#[tokio::test]
async fn holding_enter_sends_a_password_once() {
    let mut app = app_with(datadam_core::testing::ports());
    let c = ConnectionConfig::new(DriverKind::MySql);
    let conn = c.id;
    app.config.upsert(c);
    let mut window = Window::new(app, (1300.0, 800.0));
    window.update(Message::Do(Action::Connect(conn))).await;
    assert!(window.app.password_prompt.is_some());
    window.send(iced_test::simulator::typewrite("abc").collect());
    hold_enter(&mut window, Modifiers::empty());
    let sends = |m: &Message| matches!(m, Message::PromptSubmit);
    assert!(!window.sent.iter().any(sends));
    window.key(Named::Enter);
    assert!(window.sent.iter().any(sends));
}
