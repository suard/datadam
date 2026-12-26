//! The row editor's checkbox and date picker, driven through `App::update`.

use datadam::app::{App, Message};
use datadam::ui::date_picker::PickerMessage;
use datadam::ui::row_editor::{FieldSpec, InputKind, Mode, RowEditor, RowEditorMessage};
use datadam_core::domain::Dialect;

fn spec(name: &str, column_type: &str, input: InputKind) -> FieldSpec {
    FieldSpec {
        name: name.into(),
        column_type: column_type.into(),
        nullable: true,
        is_key: false,
        auto_increment: false,
        default: None,
        binary: false,
        long_text: false,
        input,
        dialect: Dialect::MySql,
    }
}

/// An app showing the "Add row" dialog for a boolean and a datetime.
fn app() -> App {
    let mut app = App::new(datadam_core::testing::ports());
    app.row_editor = Some(RowEditor::new(
        1,
        "shop".into(),
        "orders".into(),
        vec![
            spec("paid", "tinyint(1)", InputKind::Bool),
            spec("placed_at", "datetime", InputKind::DateTime),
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
