//! The row editor's checkbox and date picker, driven through `App::update`.

use datadam::app::{App, Message};
use datadam::ui::date_picker::PickerMessage;
use datadam::ui::row_editor::{Mode, RowEditor, RowEditorMessage};
use datadam_core::domain::{ColumnInfo, Dialect};

mod window;
use window::app_with;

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
