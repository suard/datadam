//! Undo and redo in the SQL editor, with the keys and the real view.

mod window;

use datadam::app::{Action, Message, TabKind};
use datadam::ui::fill::PER_UPDATE;
use datadam_core::domain::{ConnectionConfig, DriverKind};
use iced::keyboard::{self, Key, Location, Modifiers, key};
use iced::widget::text_editor::{self, Edit};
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
        text: modifiers.is_empty().then(|| letter.into()),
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

fn edit(window: &mut Window, tab: u64, edit: Edit) {
    window.tell(Message::Editor(tab, text_editor::Action::Edit(edit)));
}

fn paste(text: &str) -> Edit {
    Edit::Paste(std::sync::Arc::new(text.into()))
}

/// The line and the column of the caret, and what is selected.
fn caret(window: &Window, tab: u64) -> ((usize, usize), Option<String>) {
    let TabKind::Sql(s) = &window.app.tab(tab).unwrap().kind else {
        panic!("not a SQL tab");
    };
    let at = s.editor.cursor().position;
    ((at.line, at.column), s.editor.selection())
}

/// Has all text go in, with keys pressed before each `update`. Gives how many
/// there were. `before` is how much was in the editor before the first.
fn fill_up(window: &mut Window, tab: u64, before: usize) -> usize {
    let mut updates = 0;
    let mut len = text(window, tab).len();
    assert!(len.saturating_sub(before) <= PER_UPDATE, "{len}");
    loop {
        if matches!(&window.app.tab(tab).unwrap().kind, TabKind::Sql(s) if s.is_filling()) {
            press(window, "x", key::Code::KeyX, Modifiers::empty());
            window.key(iced::keyboard::key::Named::ArrowUp);
            press(window, "z", key::Code::KeyZ, Modifiers::COMMAND);
            assert_eq!(text(window, tab).len(), len);
        }
        if !window.go_on_filling() {
            return updates;
        }
        updates += 1;
        let now = text(window, tab).len();
        assert!(now - len <= PER_UPDATE, "{len} to {now}");
        len = now;
    }
}

#[test]
fn undo_puts_a_large_text_back_in_pieces() {
    let line = "SELECT a, b, c FROM orders WHERE id = 1;\n";
    let lines = 1024 * 1024 / line.len();
    let large = line.repeat(lines);
    let whole = format!("{SQL}{large}");
    let (mut window, tab) = desk();
    window.click_at(Point::new(900.0, 200.0));

    edit(&mut window, tab, paste(&large));
    assert!(fill_up(&mut window, tab, SQL.len()) >= 3);
    assert!(text(&window, tab) == whole);
    assert_eq!(caret(&window, tab), ((lines, 0), None));

    window.tell(Message::UndoEdit { tab, redo: false });
    fill_up(&mut window, tab, whole.len());
    assert_eq!(text(&window, tab), SQL);
    assert_eq!(caret(&window, tab), ((0, SQL.len()), None));

    window.tell(Message::UndoEdit { tab, redo: true });
    assert!(fill_up(&mut window, tab, SQL.len()) >= 3);
    assert!(text(&window, tab) == whole);
    assert_eq!(caret(&window, tab), ((lines, 0), None));

    window.tell(Message::Editor(tab, text_editor::Action::SelectAll));
    edit(&mut window, tab, Edit::Backspace);
    fill_up(&mut window, tab, whole.len());
    assert_eq!(text(&window, tab), "");
    // The editor still has the focus.
    press(&mut window, "y", key::Code::KeyY, Modifiers::empty());
    assert_eq!(text(&window, tab), "y");
    window.tell(Message::UndoEdit { tab, redo: false });
    assert_eq!(text(&window, tab), "");

    window.tell(Message::UndoEdit { tab, redo: false });
    assert!(fill_up(&mut window, tab, 0) >= 4);
    assert!(text(&window, tab) == whole);
    let (at, selected) = caret(&window, tab);
    assert_eq!(at, (lines, 0));
    assert!(selected.as_deref() == Some(&whole));
}

#[test]
fn a_large_paste_is_one_step() {
    let (mut window, tab) = desk();
    let large = "SELECT 'é';\r\n".repeat(50_000);
    edit(&mut window, tab, Edit::Insert(';'));
    edit(&mut window, tab, paste(&large));
    window.fill_up();
    edit(&mut window, tab, Edit::Insert('x'));
    assert!(text(&window, tab) == format!("{SQL};{large}x"));
    for expected in [format!("{SQL};{large}"), format!("{SQL};"), SQL.into()] {
        window.tell(Message::UndoEdit { tab, redo: false });
        window.fill_up();
        assert!(text(&window, tab) == expected);
    }
}
