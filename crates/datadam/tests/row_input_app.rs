//! The row editor's checkbox and date picker, driven through `App::update`.

use std::sync::Arc;

use datadam::app::{Action, App, Message};
use datadam::ui::date_picker::PickerMessage;
use datadam::ui::row_editor::{Mode, RowEditor, RowEditorMessage, Status};
use datadam::worker::Response;
use datadam_core::domain::{
    Cell, ColumnInfo, ColumnMeta, ConnectionConfig, Dialect, DriverKind, EditValue, IndexInfo,
    ResultSet, RowEdit, RowKey, TableStructure,
};
use datadam_core::ports::Ports;
use datadam_core::testing::{FakeConnector, FakeDatabase, script};
use iced::Task;
use iced::keyboard::key::Named;
use iced::widget::text_editor;

mod window;
use window::{Window, answers, app_with};

fn column(name: &str, column_type: &str) -> ColumnInfo {
    ColumnInfo {
        name: name.into(),
        column_type: column_type.into(),
        nullable: true,
        key: String::new(),
        default: None,
        extra: String::new(),
        comment: String::new(),
    }
}

fn key(id: &str) -> RowKey {
    RowKey(vec![("id".into(), id.into())])
}

fn text(value: &str) -> Cell {
    Cell::Text(value.into())
}

const LINE: &str = "some text of a line\n";

/// A window with the dialog for the row 7, which was just fetched: short columns with
/// "a", and at the end a column with this text.
fn window_with(columns: usize, body: &str) -> Window {
    let mut app = app_with(datadam_core::testing::ports());
    let mut infos: Vec<_> = (0..columns)
        .map(|i| column(&format!("c{i}"), "varchar(9)"))
        .collect();
    infos.push(column("body", "longtext"));
    let (database, table) = ("shop".into(), "orders".into());
    let mode = Mode::Edit(key("7"));
    app.row_editor = Some(RowEditor::new(
        1,
        database,
        table,
        Dialect::MySql,
        &infos,
        mode,
    ));
    let mut window = Window::new(app, (1280.0, 800.0));
    let mut cells = vec![text("a"); columns];
    cells.push(text(body));
    window.tell(row(1, cells));
    window
}

fn row(tab: u64, cells: Vec<Cell>) -> Message {
    Message::Worker(Response::RowFetched(tab, Ok(cells)))
}

fn loads(window: &Window) -> bool {
    matches!(editor(&window.app).status, Status::Loading)
}

/// What Save would write.
fn set(app: &App) -> Vec<(String, EditValue)> {
    match editor(app).edit() {
        Some(RowEdit::Update { set, .. }) => set,
        other => panic!("expected an update, got {:?}", other.is_some()),
    }
}

/// An app showing the "Add row" dialog for a boolean and a datetime.
fn app() -> App {
    let mut app = app_with(datadam_core::testing::ports());
    app.row_editor = Some(RowEditor::new(
        1,
        "shop".into(),
        "orders".into(),
        Dialect::MySql,
        &[
            column("paid", "tinyint(1)"),
            column("placed_at", "datetime"),
        ],
        Mode::Insert { from: None },
    ));
    app
}

fn editor(app: &App) -> &RowEditor {
    app.row_editor.as_ref().expect("row editor open")
}

fn simulator(app: &App) -> iced_test::Simulator<'_, Message> {
    iced_test::Simulator::with_size(datadam::ui::style::settings(), (1280.0, 800.0), app.view())
}

#[test]
fn the_dialog_shows_a_checkbox_and_a_picker_button() {
    let app = app();
    let mut ui = simulator(&app);
    assert!(ui.find("📅").is_ok());
    assert_eq!(editor(&app).checkbox(0), Some(false));
}

#[test]
fn the_picker_opens_over_the_dialog() {
    let mut app = app();
    let _ = app.update(Message::RowEditor(RowEditorMessage::OpenPicker(1)));
    assert!(editor(&app).picker().is_some());
    let mut ui = simulator(&app);
    assert!(ui.find("Pick a date and time").is_ok());
    assert!(ui.find("Done").is_ok());
}

#[test]
fn escape_closes_the_picker_before_the_dialog() {
    let mut app = app();
    let _ = app.update(Message::RowEditor(RowEditorMessage::OpenPicker(1)));
    let _ = app.update(Message::Escape);
    assert!(editor(&app).picker().is_none());
    let _ = app.update(Message::Escape);
    assert!(app.row_editor.is_none());
}

#[test]
fn picking_now_fills_the_field() {
    let mut app = app();
    let _ = app.update(Message::RowEditor(RowEditorMessage::OpenPicker(1)));
    let _ = app.update(Message::RowEditor(RowEditorMessage::Picker(
        PickerMessage::Now,
    )));
    let edit = editor(&app).edit().expect("an insert");
    let text = format!("{edit:?}");
    assert!(text.contains("placed_at"), "{text}");
}

/// Without scrolling to it: Save waits for it.
#[test]
fn a_large_value_far_down_loads_too() {
    let mut window = window_with(60, &LINE.repeat(30_000));
    assert!(loads(&window));
    assert!(window.shows("Loading row…") && window.shows("c0"));
    window.fill_up();
    assert!(!loads(&window));
    assert!(window.shows("No changes yet"));
    window.tell(Message::RowEditor(RowEditorMessage::Line(0, "b".into())));
    let sql = "UPDATE `shop`.`orders` SET `c0` = 'b' WHERE `id` = '7' LIMIT 1";
    assert!(window.shows(sql));
    // All of it is there.
    window.tell(Message::RowEditor(RowEditorMessage::Editor(
        60,
        text_editor::Action::Edit(text_editor::Edit::Insert('x')),
    )));
    let body = format!("x{}", LINE.repeat(30_000));
    assert!(set(&window.app)[1] == ("body".into(), EditValue::Text(body)));
}

#[test]
fn the_keyboard_works_while_a_value_loads() {
    let mut window = window_with(3, &LINE.repeat(60_000));
    assert!(window.go_on_filling());
    // The first field, which shows "a".
    let label = window.visible("c0").expect("the first field");
    window.click_at(label.center() + iced::Vector::new(300.0, 8.0));
    window.send(iced_test::simulator::typewrite("b").collect());
    window.key(Named::Enter);
    assert!(loads(&window), "Enter does not save yet");
    window.fill_up();
    // It still has the focus.
    window.send(iced_test::simulator::typewrite("c").collect());
    assert!(!loads(&window));
    let [(name, EditValue::Text(value))] = &set(&window.app)[..] else {
        panic!("one field changed")
    };
    let mut letters: Vec<_> = value.chars().collect();
    letters.sort_unstable();
    assert_eq!((name.as_str(), letters), ("c0", vec!['a', 'b', 'c']));
    window.key(Named::Enter);
    assert!(matches!(editor(&window.app).status, Status::Saving));
}

#[test]
fn the_dialog_can_close_and_open_while_a_value_loads() {
    let mut window = window_with(2, &LINE.repeat(60_000));
    assert!(window.go_on_filling());
    let late = answers(Task::batch(std::mem::take(&mut window.tasks)));
    assert!(late.iter().any(|m| matches!(m, Message::GoOnFilling(..))));
    window.tell(Message::Escape);
    assert!(window.app.row_editor.is_none());
    for message in &late {
        window.tell(message.clone());
    }

    // Another row, whose text was not laid out yet.
    let newer = "newer\n".repeat(60_000);
    let mode = Mode::Insert {
        from: Some(key("8")),
    };
    window.app.row_editor = Some(RowEditor::new(
        1,
        "shop".into(),
        "orders".into(),
        Dialect::MySql,
        &[
            column("a", "int"),
            column("b", "int"),
            column("body", "longtext"),
        ],
        mode,
    ));
    window.tell(row(1, vec![text("1"), text("2"), text(&newer)]));
    let done = |window: &Window| {
        let (_, fill) = editor(&window.app).next_fill().expect("it loads");
        fill.done().len()
    };
    let before = done(&window);
    for message in late {
        window.tell(message);
    }
    assert_eq!(done(&window), before);
    window.fill_up();
    let Some(RowEdit::Insert { values, .. }) = editor(&window.app).edit() else {
        panic!("expected an insert")
    };
    assert!(values[2] == ("body".into(), EditValue::Text(newer)));
}

/// The next piece is asked for once, whatever else happens meanwhile.
#[test]
fn typing_does_not_have_more_go_in_per_frame() {
    let mut window = window_with(2, &LINE.repeat(100_000));
    assert!(window.go_on_filling());
    for i in 0..5 {
        let value = RowEditorMessage::Line(0, i.to_string());
        window.tell(Message::RowEditor(value));
    }
    let next = answers(Task::batch(std::mem::take(&mut window.tasks)));
    let fills = |m: &&Message| matches!(m, Message::GoOnFilling(..));
    assert_eq!(next.iter().filter(fills).count(), 1);
}

/// With a late answer the values of one row would be saved in another.
#[test]
fn the_answer_for_another_row_is_not_used() {
    let server = Arc::new(FakeDatabase::with_flavor(DriverKind::MySql));
    let mut app = app_with(Ports {
        connector: Arc::new(FakeConnector::to(server)),
        ..datadam_core::testing::ports()
    });
    let mut config = ConnectionConfig::new(DriverKind::MySql);
    config.password = "secret".into();
    let conn = config.id;
    app.config.upsert(config);
    let settle = |app: &mut App, task: Task<Message>| {
        let mut tasks = vec![task];
        while let Some(task) = tasks.pop() {
            for message in answers(task) {
                tasks.push(app.update(message));
            }
        }
    };
    let task = app.update(Message::Do(Action::OpenData {
        conn,
        database: "shop".into(),
        table: "orders".into(),
    }));
    settle(&mut app, task);
    let tab = app.active_tab.expect("a tab");
    let structure = TableStructure {
        columns: vec![column("id", "int"), column("name", "varchar(9)")],
        indexes: vec![IndexInfo {
            name: "PRIMARY".into(),
            unique: true,
            primary: true,
            columns: vec!["id".into()],
            index_type: "BTREE".into(),
        }],
        ddl: String::new(),
    };
    let _ = app.update(Message::Worker(Response::Structure(tab, Ok(structure))));
    let meta = |name: &str| ColumnMeta {
        name: name.into(),
        type_name: "INT".into(),
        origin: None,
    };
    let rows = ResultSet {
        columns: vec![meta("id"), meta("name")],
        rows: vec![vec![text("7"), text("Ada")], vec![text("8"), text("Bob")]].into(),
        ..ResultSet::default()
    };
    let _ = app.update(Message::Worker(Response::QueryDone {
        tab,
        sql: script(Dialect::MySql, "SELECT 1"),
        result: Ok(vec![rows].into()),
        lost_session: false,
        in_transaction: None,
        session_database: None,
    }));

    let edit = |app: &mut App, row| {
        let task = app.update(Message::Do(Action::EditRow(tab, row)));
        let answers = answers(task);
        let [Message::RowAnswered { key, .. }] = &answers[..] else {
            panic!("not one answer: {answers:?}")
        };
        key.clone()
    };
    let answer = |key: &RowKey, name: &str| Message::RowAnswered {
        key: key.clone(),
        response: Response::RowFetched(tab, Ok(vec![text(&key.0[0].1), text(name)])),
    };
    let ada = edit(&mut app, 0);
    let _ = app.update(Message::Escape);
    let bob = edit(&mut app, 1);
    assert_eq!((&ada, &bob), (&key("7"), &key("8")));
    let _ = app.update(answer(&ada, "Ada"));
    assert!(matches!(editor(&app).status, Status::Loading));
    let _ = app.update(answer(&bob, "Bob"));
    assert!(matches!(editor(&app).status, Status::Ready));
    let _ = app.update(Message::RowEditor(RowEditorMessage::Line(1, "Ada".into())));
    assert_eq!(set(&app), [("name".into(), EditValue::Text("Ada".into()))]);
}
