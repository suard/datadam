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
use iced::keyboard::key::Named;
use iced::keyboard::{self, Key, Modifiers};
use iced::widget::text_editor;
use iced::{Event, Point, Rectangle, Task, mouse};

mod window;
use window::{Window, answers, app_with, wait_for};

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
    window.tell(fetched(0, cells));
    window
}

/// The answer for the dialog with this number.
fn fetched(number: u64, cells: Vec<Cell>) -> Message {
    let result = Ok(cells);
    Message::Worker(Response::RowFetched { number, result })
}

fn loads(window: &Window) -> bool {
    matches!(
        editor(&window.app).status,
        Status::Loading | Status::Filling
    )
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
    window.tell(fetched(0, vec![text("1"), text("2"), text(&newer)]));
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

/// A window with a tab that shows these rows of `id` and `name`, on a connection.
fn window_on_a_server(rows: &[[&str; 2]]) -> (Window, u64) {
    let server = Arc::new(FakeDatabase::with_flavor(DriverKind::MySql));
    let mut app = app_with(Ports {
        connector: Arc::new(FakeConnector::to(server)),
        ..datadam_core::testing::ports()
    });
    let mut config = ConnectionConfig::new(DriverKind::MySql);
    config.password = "secret".into();
    let conn = config.id;
    app.config.upsert(config);
    let mut tasks = vec![app.update(Message::Do(Action::OpenData {
        conn,
        database: "shop".into(),
        table: "orders".into(),
    }))];
    while let Some(task) = tasks.pop() {
        for message in answers(task) {
            tasks.push(app.update(message));
        }
    }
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
    let rows: Vec<_> = rows.iter().map(|r| r.map(text).to_vec()).collect();
    let rows = ResultSet {
        columns: vec![meta("id"), meta("name")],
        rows: rows.into(),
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
    (Window::new(app, (1280.0, 800.0)), tab)
}

/// Opens the dialog for a row. Gives the answer of the server, but with these values.
fn fetch(window: &mut Window, tab: u64, row: usize, values: [&str; 2]) -> Message {
    let task = window.app.update(Message::Do(Action::EditRow(tab, row)));
    let answers = answers(task);
    let cells = values.map(text).to_vec();
    match &answers[..] {
        [Message::Worker(Response::RowFetched { number, .. })] => fetched(*number, cells),
        _ => panic!("not one answer: {answers:?}"),
    }
}

/// With a late answer the values of one row would be saved in another.
#[test]
fn the_answer_for_another_row_is_not_used() {
    let (mut window, tab) = window_on_a_server(&[["7", "Ada"], ["8", "Bob"]]);
    let ada = fetch(&mut window, tab, 0, ["7", "Ada"]);
    window.tell(Message::Escape);
    let bob = fetch(&mut window, tab, 1, ["8", "Bob"]);
    window.tell(ada);
    assert!(loads(&window));
    window.tell(bob);
    assert!(!loads(&window));
    window.tell(Message::RowEditor(RowEditorMessage::Line(1, "Ada".into())));
    let ada = ("name".into(), EditValue::Text("Ada".into()));
    assert_eq!(set(&window.app), [ada]);
}

/// The row can be another one by the time that it is opened again.
#[test]
fn the_answer_for_a_closed_dialog_of_the_same_row_is_not_used() {
    let (mut window, tab) = window_on_a_server(&[["7", "Ada"]]);
    let old = fetch(&mut window, tab, 0, ["7", "Ada"]);
    window.tell(Message::Escape);
    let new = fetch(&mut window, tab, 0, ["7", "Grace"]);
    window.tell(old.clone());
    assert!(loads(&window), "it waits for its own answer");
    window.tell(new);
    window.tell(old);
    // Compared with what the server has now.
    window.tell(Message::RowEditor(RowEditorMessage::Line(
        1,
        "Grace".into(),
    )));
    assert_eq!(editor(&window.app).edit(), None);
    assert!(matches!(editor(&window.app).status, Status::Ready));
}

/// A window with the dialog for the row 7 of a table with these columns.
fn window_of(dialect: Dialect, columns: &[ColumnInfo], cells: Vec<Cell>) -> Window {
    let mut app = app_with(datadam_core::testing::ports());
    let (database, table) = ("shop".into(), "orders".into());
    let mode = Mode::Edit(key("7"));
    let editor = RowEditor::new(1, database, table, dialect, columns, mode);
    app.row_editor = Some(editor);
    let mut window = Window::new(app, (1280.0, 800.0));
    window.tell(fetched(0, cells));
    window
}

/// PostgreSQL sends `bytea` as text with `bytea_output = 'escape'`. Such a field has
/// no editor on screen, so nothing would ever tell that it was laid out.
#[test]
fn a_long_binary_value_does_not_keep_the_dialog_loading() {
    let long = "\\001a".repeat(300_000);
    let blob = Cell::Binary {
        len: 9_000,
        preview: "0xDEAD".into(),
    };
    let start = format!("{}… (1,500,000 characters)", &long[..200]);
    for (cell, label) in [
        (text(&long), start.as_str()),
        (Cell::Null, "NULL"),
        (blob, "[BLOB 9000 bytes]"),
    ] {
        let columns = [column("name", "text"), column("photo", "bytea")];
        let cells = vec![text("Ada"), cell];
        let mut window = window_of(Dialect::Postgres, &columns, cells);
        window.fill_up();
        assert!(!loads(&window));
        assert!(window.shows(label), "{label}");
        let longest = window.texts().iter().map(String::len).max();
        assert!(longest < Some(1_000), "{longest:?}");
        window.tell(Message::RowEditor(RowEditorMessage::Editor(
            0,
            text_editor::Action::Edit(text_editor::Edit::Insert('x')),
        )));
        let name = ("name".into(), EditValue::Text("xAda".into()));
        assert_eq!(set(&window.app), [name]);
    }
}

/// Whatever a column is, its editor is on screen when text has to go into it.
#[test]
fn a_large_value_loads_in_every_kind_of_column() {
    let long = LINE.repeat(1_000);
    let types = [
        (Dialect::MySql, "longtext", ""),
        (Dialect::MySql, "longtext", "STORED GENERATED"),
        (Dialect::MySql, "varchar(20000)", "auto_increment"),
        (Dialect::MySql, "json", ""),
        (Dialect::MySql, "longblob", ""),
        (Dialect::MySql, "tinyint(1)", ""),
        (Dialect::MySql, "datetime", ""),
        (Dialect::Postgres, "text", ""),
        (Dialect::Postgres, "boolean", ""),
        (Dialect::Postgres, "date", ""),
        (Dialect::Postgres, "bytea", ""),
        (Dialect::Postgres, "my_domain", ""),
    ];
    for (dialect, column_type, extra) in types {
        for value in [long.clone(), "x".repeat(20_000)] {
            let mut info = column("c", column_type);
            info.extra = extra.into();
            let columns = [info, column("last", "text")];
            let cells = vec![text(&value), text(&long)];
            let mut window = window_of(dialect, &columns, cells);
            window.tell(Message::RowEditor(RowEditorMessage::Null(0, true)));
            window.fill_up();
            assert!(!loads(&window), "{column_type} {extra}");
        }
    }
}

/// A window with one column of a single line, which has the focus with the cursor at the
/// start.
fn one_line(value: &str) -> Window {
    let columns = [column("name", "varchar(20000)")];
    let mut window = window_of(Dialect::MySql, &columns, vec![text(value)]);
    window.fill_up();
    let label = window.visible("name").expect("the field");
    window.click_at(label.center() + iced::Vector::new(200.0, 8.0));
    window.key(Named::Home);
    window
}

const LONG: usize = 5_000;

fn press(window: &mut Window, key: Key, text: Option<&str>, modifiers: Modifiers) {
    let physical_key =
        keyboard::key::Physical::Unidentified(keyboard::key::NativeCode::Unidentified);
    window.send(vec![
        Event::Keyboard(keyboard::Event::ModifiersChanged(modifiers)),
        Event::Keyboard(keyboard::Event::KeyPressed {
            modified_key: key.clone(),
            key,
            physical_key,
            location: keyboard::Location::Standard,
            modifiers,
            text: text.map(Into::into),
            repeat: false,
        }),
        Event::Keyboard(keyboard::Event::ModifiersChanged(Modifiers::empty())),
    ]);
}

/// It shows only the start of the value, so a line break could be saved unseen.
#[test]
fn enter_saves_in_a_long_value_of_one_line() {
    let ways = [
        Modifiers::empty(),
        Modifiers::SHIFT,
        Modifiers::CTRL,
        Modifiers::ALT,
    ];
    for long in [false, true] {
        for modifiers in ways {
            let value = "v".repeat(if long { LONG } else { 5 });
            let mut window = one_line(&value);
            window.send(iced_test::simulator::typewrite("x").collect());
            press(&mut window, Key::Named(Named::Enter), Some("\r"), modifiers);
            let what = format!("{long} {modifiers:?}");
            assert!(
                matches!(editor(&window.app).status, Status::Saving),
                "{what}"
            );
            assert!(set(&window.app) == [("name".into(), EditValue::Text(format!("x{value}")))]);
        }
    }
    // None of these gives a line break either.
    for (key, text) in [("j", "\n"), ("m", "\r")] {
        let mut window = one_line(&"v".repeat(LONG));
        press(
            &mut window,
            Key::Character(key.into()),
            Some(text),
            Modifiers::CTRL,
        );
        assert_eq!(editor(&window.app).edit(), None);
    }
}

/// The multi-line editor takes out what the field for one line does.
#[test]
fn a_paste_in_a_long_value_of_one_line_has_no_line_breaks() {
    for pasted in [
        "a\nb",
        "a\r\nb\n",
        "a\rb",
        "\ta\u{7}b\u{85}é",
        "\n",
        "a\u{2028}b",
    ] {
        let start = |value: &str| {
            let mut window = one_line(value);
            window.clipboard = Some(pasted.into());
            press(
                &mut window,
                Key::Character("v".into()),
                None,
                Modifiers::COMMAND,
            );
            window.fill_up();
            match editor(&window.app).edit() {
                Some(RowEdit::Update { set, .. }) => match &set[..] {
                    [(_, EditValue::Text(now))] => now.strip_suffix(value).map(String::from),
                    _ => None,
                },
                _ => Some(String::new()),
            }
        };
        let short = start("v");
        assert!(short.is_some(), "{pasted:?}");
        assert_eq!(start(&"v".repeat(LONG)), short, "{pasted:?}");
    }
}

#[test]
fn enter_is_a_new_line_where_there_were_some() {
    for ending in ["\n", "\r"] {
        let value = format!("{}{ending}v", "v".repeat(LONG));
        let mut window = one_line(&value);
        press(
            &mut window,
            Key::Named(Named::Enter),
            Some("\r"),
            Modifiers::empty(),
        );
        assert!(matches!(editor(&window.app).status, Status::Ready));
        assert!(set(&window.app) == [("name".into(), EditValue::Text(format!("\n{value}")))]);
    }
}

/// A window with the dialog for a row of this many columns of text, with "value 7" in
/// the column "c7".
fn wide_row(columns: usize, column_type: &str) -> Window {
    let infos: Vec<_> = (0..columns)
        .map(|i| column(&format!("c{i}"), column_type))
        .collect();
    let cells = (0..columns).map(|i| text(&format!("value {i}"))).collect();
    window_of(Dialect::MySql, &infos, cells)
}

/// Until nothing follows from what happened any more.
fn settle(window: &mut Window) {
    window.redraw();
    while !window.tasks.is_empty() {
        let tasks = std::mem::take(&mut window.tasks);
        wait_for(window.finish(Task::batch(tasks)));
        window.redraw();
    }
}

/// Turns the wheel over the names of the fields: an editor would scroll itself.
fn wheel(window: &mut Window, y: f32) {
    window.move_to(Point::new(400.0, 400.0));
    let delta = mouse::ScrollDelta::Pixels { x: 0.0, y: -y };
    window.send(vec![Event::Mouse(mouse::Event::WheelScrolled { delta })]);
    settle(window);
}

#[test]
fn the_dialog_draws_the_same_for_any_number_of_columns() {
    for column_type in ["varchar(9)", "text"] {
        let drawn = |columns: usize| {
            let mut window = wide_row(columns, column_type);
            settle(&mut window);
            assert!(!loads(&window));
            [0.0, 1_000.0, 1.0e6].map(|y| {
                wheel(&mut window, y);
                window.texts().len()
            })
        };
        assert_eq!(drawn(100), drawn(1_000), "{column_type}");
    }
}

/// Every field between the first and the last one in view is there, also right after
/// the list was scrolled.
#[test]
fn no_field_is_missing_while_scrolling() {
    for column_type in [
        "varchar(9)",
        "text",
        "enum('one','two','three','four','five')",
    ] {
        let mut window = wide_row(200, column_type);
        settle(&mut window);
        let mut last = 0;
        for y in [0.0, 30.0, 300.0, 2_000.0, -700.0, 1.0e6, -90.0, -1.0e6] {
            wheel(&mut window, y);
            let mut seen: Vec<(usize, Rectangle)> = (0..200)
                .filter_map(|i| Some((i, window.visible(&format!("c{i}"))?)))
                .collect();
            seen.sort_by_key(|(i, _)| *i);
            assert!(seen.len() >= 3, "{column_type} {y}: {seen:?}");
            for pair in seen.windows(2) {
                let [(a, above), (b, below)] = pair else {
                    unreachable!()
                };
                assert_eq!(a + 1, *b, "{column_type} {y}");
                let step = below.y - above.y;
                assert!((20.0..160.0).contains(&step), "{column_type} {y}: {step}");
            }
            // They reach from the top of the list to its end.
            let line = window.visible("No changes yet").expect("the line below").y;
            let (top, bottom) = (seen[0].1.y, seen.last().unwrap().1.y);
            assert!(
                top < 330.0 && line - bottom < 160.0,
                "{column_type} {y}: {seen:?}"
            );
            last = seen.last().unwrap().0;
        }
        assert!(last < 20, "back at the start");
    }
}

#[test]
fn a_field_far_down_can_be_changed_and_saved() {
    for column_type in ["varchar(9)", "text"] {
        let mut window = wide_row(1_000, column_type);
        settle(&mut window);
        wheel(&mut window, 1.0e6);
        let label = window.visible("c999").expect("the last field");
        window.click_at(label.center() + iced::Vector::new(250.0, 8.0));
        window.key(Named::End);
        window.send(iced_test::simulator::typewrite("x").collect());
        let far = ("c999".to_string(), EditValue::Text("value 999x".into()));
        assert_eq!(set(&window.app), std::slice::from_ref(&far));
        // It keeps the focus and what was typed while others are in view.
        wheel(&mut window, -1.0e6);
        assert!(window.visible("c0").is_some() && window.visible("c999").is_none());
        window.send(iced_test::simulator::typewrite("y").collect());
        let far = (far.0, EditValue::Text("value 999xy".into()));
        assert_eq!(set(&window.app), [far]);
    }
}

/// The copy of a row has all of its values, whatever was in view.
#[test]
fn a_duplicate_has_the_fields_that_were_never_in_view() {
    let columns: Vec<_> = (0..300).map(|i| column(&format!("c{i}"), "text")).collect();
    let value = |i: usize| match i {
        // One that goes in piece by piece, and one with other line ends.
        150 => LINE.repeat(30_000),
        151 => "a\r\nb\rc".into(),
        _ => format!("value {i}\n").repeat(5),
    };
    let mut app = app_with(datadam_core::testing::ports());
    let mode = Mode::Insert {
        from: Some(key("7")),
    };
    let editor_of = RowEditor::new(
        1,
        "shop".into(),
        "orders".into(),
        Dialect::MySql,
        &columns,
        mode,
    );
    app.row_editor = Some(editor_of);
    let mut window = Window::new(app, (1280.0, 800.0));
    window.tell(fetched(0, (0..300).map(|i| text(&value(i))).collect()));
    assert!(loads(&window));
    settle(&mut window);
    window.fill_up();
    assert!(!loads(&window), "it does not stay so");
    let Some(RowEdit::Insert { values, .. }) = editor(&window.app).edit() else {
        panic!("expected an insert")
    };
    assert_eq!(values.len(), 300);
    for (i, (name, is)) in values.into_iter().enumerate() {
        assert_eq!(name, format!("c{i}"));
        assert!(is == EditValue::Text(value(i)), "{name}");
    }
}

/// Many large values that are not in view follow in turn.
#[test]
fn large_values_out_of_view_do_not_keep_the_dialog_loading() {
    let columns: Vec<_> = (0..60).map(|i| column(&format!("c{i}"), "text")).collect();
    let large = LINE.repeat(20_000);
    let cells = vec![text(&large); 60];
    let mut window = window_of(Dialect::MySql, &columns, cells);
    assert!(loads(&window));
    window.fill_up();
    assert!(!loads(&window) && editor(&window.app).edit().is_none());
    wheel(&mut window, 3_000.0);
    window.fill_up();
    let change = text_editor::Action::Edit(text_editor::Edit::Insert('x'));
    window.tell(Message::RowEditor(RowEditorMessage::Editor(59, change)));
    let last = ("c59".into(), EditValue::Text(format!("x{large}")));
    assert!(set(&window.app) == [last]);
}

/// Once so much was counted that a small value counts as a large one too, whole
/// groups of them fit in their fields at once.
#[test]
fn small_values_behind_many_large_ones_are_all_there_before_save() {
    let columns: Vec<_> = (0..80).map(|i| column(&format!("c{i}"), "text")).collect();
    let value = |i: usize| match i {
        0..16 => format!("{}\n", "x".repeat(127)).repeat(256 * 1024 / 128),
        _ => format!("small {i}"),
    };
    for mode in [
        Mode::Edit(key("7")),
        Mode::Insert {
            from: Some(key("7")),
        },
    ] {
        let edits = matches!(mode, Mode::Edit(_));
        let mut app = app_with(datadam_core::testing::ports());
        let (database, table) = ("shop".into(), "orders".into());
        let dialog = RowEditor::new(1, database, table, Dialect::MySql, &columns, mode);
        app.row_editor = Some(dialog.with_caution(true));
        let mut window = Window::new(app, (1280.0, 800.0));
        window.tell(fetched(0, (0..80).map(|i| text(&value(i))).collect()));
        while window.go_on_filling() {
            if !loads(&window) {
                break;
            }
        }
        assert!(!loads(&window));
        if edits {
            // Only a value that is in its field can be edited.
            for i in 16..80 {
                let x = text_editor::Action::Edit(text_editor::Edit::Insert('x'));
                window.tell(Message::RowEditor(RowEditorMessage::Editor(i, x)));
            }
        }
        let saved: Vec<String> = match editor(&window.app).edit() {
            Some(RowEdit::Insert { values, .. }) => values.into_iter().map(|v| v.0).collect(),
            Some(RowEdit::Update { set, .. }) => set.into_iter().map(|v| v.0).collect(),
            other => panic!("{other:?}"),
        };
        let sql = editor(&window.app).preview().expect("the SQL");
        let shown = (0..80).map(|i| format!("c{i}"));
        let shown: Vec<_> = shown.filter(|c| sql.contains(&format!("`{c}`"))).collect();
        let count = if edits { 64 } else { 80 };
        assert_eq!((shown.len(), saved.len()), (count, count), "edits: {edits}");
        assert_eq!(shown, saved);
    }
}

/// iced lays out all of a text, also what has to be scrolled to.
#[test]
fn the_sql_of_a_copy_of_a_wide_row_is_cut_on_the_screen_only() {
    let shown = |count: usize| {
        let columns: Vec<_> = (0..count)
            .map(|i| column(&format!("c{i}"), "varchar(9)"))
            .collect();
        let mode = Mode::Insert {
            from: Some(key("7")),
        };
        let (database, table) = ("shop".into(), "orders".into());
        let mut app = app_with(datadam_core::testing::ports());
        app.row_editor = Some(RowEditor::new(
            1,
            database,
            table,
            Dialect::MySql,
            &columns,
            mode,
        ));
        let mut window = Window::new(app, (1280.0, 800.0));
        window.tell(fetched(0, vec![text("value"); count]));
        let Some(RowEdit::Insert { values, .. }) = editor(&window.app).edit() else {
            panic!("expected an insert")
        };
        assert_eq!(values.len(), count);
        let sql = editor(&window.app).preview().expect("the SQL").to_string();
        let texts = window.texts().into_iter();
        let shown = texts
            .filter(|t| t.starts_with("INSERT"))
            .collect::<Vec<_>>();
        (sql, shown.concat())
    };
    let (sql, on_screen) = shown(100);
    assert_eq!(on_screen, sql);
    let (sql, on_screen) = shown(3_000);
    let start = on_screen.split('…').next().unwrap();
    assert!(sql.starts_with(start) && (4_000..10_000).contains(&start.len()));
    assert!(on_screen.ends_with(" characters)"), "{on_screen}");
}
