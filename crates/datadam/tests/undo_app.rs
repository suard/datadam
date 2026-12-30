//! Undo and redo in the SQL editor, with the keys and the real view.

mod window;

use datadam::app::{Action, Message, TabKind};
use datadam_core::domain::{ConnectionConfig, DriverKind};
use iced::keyboard::{self, Key, Location, Modifiers, key};
use iced::widget::text_editor;
use iced::{Event, Point};
use window::{Window, app_with};

const SQL: &str = "SELECT 1";

/// A SQL tab with [`SQL`], and the caret at its end.
fn desk() -> (Window, u64) {
    let mut app = app_with(datadam_core::testing::ports());
    let mut c = ConnectionConfig::new(DriverKind::MariaDb);
    c.password = "secret".into();
    let conn = c.id;
    app.config.upsert(c);
    let _ = app.update(Message::Do(Action::OpenSql {
        conn,
        database: None,
        sql: SQL.into(),
    }));
    let tab = app.active_tab.unwrap();
    let end = text_editor::Action::Move(text_editor::Motion::DocumentEnd);
    let _ = app.update(Message::Editor(tab, end));
    (Window::new(app, (1280.0, 800.0)), tab)
}

fn text(window: &Window, tab: u64) -> String {
    match &window.app.tab(tab).unwrap().kind {
        TabKind::Sql(s) => s.editor.text(),
        _ => panic!("not a SQL tab"),
    }
}

fn press(window: &mut Window, letter: &str, code: key::Code, modifiers: Modifiers) {
    let key = Key::Character(letter.into());
    window.send(vec![Event::Keyboard(keyboard::Event::KeyPressed {
        key: key.clone(),
        modified_key: key,
        physical_key: key::Physical::Code(code),
        location: Location::Standard,
        modifiers,
        text: None,
        repeat: false,
    })]);
}

#[test]
fn the_keys_undo_and_redo_only_while_the_editor_has_the_focus() {
    let (mut window, tab) = desk();
    let command = Modifiers::COMMAND;
    let _ = window.app.update(Message::Editor(
        tab,
        text_editor::Action::Edit(text_editor::Edit::Insert('2')),
    ));
    press(&mut window, "z", key::Code::KeyZ, command);
    assert_eq!(text(&window, tab), "SELECT 12", "no focus yet");

    // Into the editor, next to its text, so that the caret stays at the end.
    window.click_at(Point::new(900.0, 200.0));
    press(&mut window, "z", key::Code::KeyZ, command);
    assert_eq!(text(&window, tab), SQL);
    press(
        &mut window,
        "z",
        key::Code::KeyZ,
        command | Modifiers::SHIFT,
    );
    assert_eq!(text(&window, tab), "SELECT 12");
    press(&mut window, "z", key::Code::KeyZ, command);
    press(&mut window, "y", key::Code::KeyY, command);
    assert_eq!(text(&window, tab), "SELECT 12");
}

#[test]
fn undo_never_goes_past_the_sql_the_tab_opened_with() {
    let (mut window, tab) = desk();
    let _ = window.app.update(Message::UndoEdit { tab, redo: false });
    assert_eq!(text(&window, tab), SQL);
}
