//! Dialog to edit, add or duplicate one table row.
//!
//! Editing and duplicating start by fetching the row again by its primary
//! key, untruncated, so a long value is never written back cut short.

use std::time::Instant;

use iced::widget::{
    button, checkbox, column, container, row, rule, scrollable, space, text, text_editor,
    text_input, tooltip,
};
use iced::{Alignment, Element, Fill, Length};

use crate::ui::anim::{self, Motion};
use crate::ui::date_picker::{self, DatePicker, PickerMessage};
use crate::ui::navigator::tip;
use crate::ui::place::{self, Named};
use crate::ui::style;
use crate::worker::TabId;
use datadam_core::domain::{Cell, ColumnInfo, Dialect, EditValue, RowEdit, RowKey};
use datadam_core::usecase::rows::{FieldInput, build_edit};

pub use datadam_core::usecase::rows::{FieldSpec, InputKind, Mode};

struct Field {
    /// Single-line value, or `None` when the multi-line editor holds it.
    line: Option<String>,
    editor: Option<text_editor::Content>,
    null: bool,
    /// The loaded value (edit mode): `None` = NULL. Binary cells show this label.
    original: Option<String>,
}

impl Field {
    fn text(&self) -> String {
        match (&self.line, &self.editor) {
            (Some(s), _) => s.clone(),
            (None, Some(e)) => e.text(),
            (None, None) => String::new(),
        }
    }

    fn value(&self) -> EditValue {
        if self.null {
            EditValue::Null
        } else {
            EditValue::Text(self.text())
        }
    }

    fn original_value(&self) -> EditValue {
        match &self.original {
            None => EditValue::Null,
            Some(s) => EditValue::Text(s.clone()),
        }
    }

    fn input(&self) -> FieldInput {
        FieldInput {
            value: self.value(),
            original: self.original_value(),
        }
    }
}

pub enum Status {
    Loading,
    /// Fetching the row failed: nothing can be saved.
    LoadFailed(String),
    Ready,
    Saving,
    Failed(String),
}

pub struct RowEditor {
    pub tab: TabId,
    pub database: String,
    pub table: String,
    pub mode: Mode,
    /// Whose SQL the preview shows.
    dialect: Dialect,
    specs: Vec<FieldSpec>,
    fields: Vec<Field>,
    pub status: Status,
    /// When the last error appeared (it shakes).
    pub failed_at: Option<Instant>,
    /// On a cautious connection: saving asks for confirmation first.
    cautious: bool,
    /// Save was pressed on a cautious connection; waiting for "Save anyway".
    confirming: bool,
    /// The date or time popup of one field.
    picker: Option<DatePicker>,
    /// When the popup opened (it fades in).
    pub picker_opened: Option<Instant>,
}

#[derive(Debug, Clone)]
pub enum RowEditorMessage {
    Line(usize, String),
    Editor(usize, text_editor::Action),
    Null(usize, bool),
    /// The checkbox of a boolean field.
    Bool(usize, bool),
    /// Adding a row: back to the column's default for this field.
    UseDefault(usize),
    /// Opens the date or time popup of a field.
    OpenPicker(usize),
    Picker(PickerMessage),
    Save,
    /// Back from the "you are about to change data" confirmation.
    Back,
    Cancel,
}

/// What the app has to do after the dialog handled a message.
pub enum RowEditorAction {
    None,
    Save(RowEdit),
    Cancel,
}

const LABEL_WIDTH: f32 = 170.0;
const DIALOG_WIDTH: f32 = 640.0;
const DIALOG_MAX_HEIGHT: f32 = 640.0;
/// Height of the field list above which it scrolls instead of growing.
const FIELDS_FIT: f32 = 360.0;
/// What is above and below the fields when everything is shown.
const AROUND_FIELDS: f32 = 370.0;
const PADDING: f32 = 16.0;
const PREVIEW_MAX_HEIGHT: f32 = 90.0;
/// Rough height of one field: name and type next to an input, or a
/// multi-line editor.
const FIELD_HEIGHT: f32 = 42.0;
const EDITOR_FIELD_HEIGHT: f32 = 110.0;

impl RowEditor {
    /// The dialog for a table with these `columns`, in the connection's
    /// dialect.
    pub fn new(
        tab: TabId,
        database: String,
        table: String,
        dialect: Dialect,
        columns: &[ColumnInfo],
        mode: Mode,
    ) -> Self {
        let specs = columns
            .iter()
            .map(|c| FieldSpec::for_column(dialect, c))
            .collect();
        Self::with_specs(tab, database, table, dialect, specs, mode)
    }

    /// Private, as `specs` have to be of the same `dialect`.
    fn with_specs(
        tab: TabId,
        database: String,
        table: String,
        dialect: Dialect,
        specs: Vec<FieldSpec>,
        mode: Mode,
    ) -> Self {
        let loading = matches!(mode, Mode::Edit(_) | Mode::Insert { from: Some(_) });
        let fields = specs
            .iter()
            .map(|s| Field {
                line: (!s.long_text).then(String::new),
                editor: s.long_text.then(text_editor::Content::new),
                null: false,
                original: None,
            })
            .collect();
        Self {
            tab,
            database,
            table,
            mode,
            dialect,
            specs,
            fields,
            status: if loading {
                Status::Loading
            } else {
                Status::Ready
            },
            failed_at: None,
            cautious: false,
            confirming: false,
            picker: None,
            picker_opened: None,
        }
    }

    /// Asks for confirmation before saving.
    pub fn with_caution(mut self, cautious: bool) -> Self {
        self.cautious = cautious;
        self
    }

    /// The key of the row to fetch before the dialog is usable, if any.
    pub fn fetch_key(&self) -> Option<&RowKey> {
        self.mode.fetch_key()
    }

    /// Fills the fields with the fetched row.
    pub fn loaded(&mut self, result: Result<Vec<Cell>, String>, now: Instant) {
        let cells = match result {
            Ok(cells) if cells.len() == self.specs.len() => cells,
            Ok(_) => {
                self.fail_load("The table changed; reload it and try again".into(), now);
                return;
            }
            Err(e) => {
                self.fail_load(e, now);
                return;
            }
        };
        let duplicate = matches!(self.mode, Mode::Insert { .. });
        for ((field, spec), cell) in self.fields.iter_mut().zip(&mut self.specs).zip(cells) {
            // A PostgreSQL domain over `bytea` has a name of its own, so there
            // the value decides too. Its label must never be written back.
            if self.dialect == Dialect::Postgres && matches!(cell, Cell::Binary { .. }) {
                spec.binary = true;
            }
            let original = match cell {
                Cell::Null => None,
                Cell::Text(s) => Some(s),
                Cell::Binary { len, .. } => Some(format!("[BLOB {len} bytes]")),
            };
            // A copy gets a fresh auto-increment value and leaves binary data out.
            if duplicate && spec.skipped_in_copy() {
                continue;
            }
            let value = original.clone().unwrap_or_default();
            field.null = original.is_none();
            if spec.long_text || value.contains('\n') {
                field.line = None;
                // A field can't wait yet for a large text to go in, piece by piece:
                // it could be saved with only a part of it.
                #[allow(clippy::disallowed_methods)]
                let editor = text_editor::Content::with_text(&value);
                field.editor = Some(editor);
            } else {
                field.line = Some(value);
                field.editor = None;
            }
            if !duplicate {
                field.original = original;
            }
        }
        self.status = Status::Ready;
    }

    fn fail_load(&mut self, e: String, now: Instant) {
        self.status = Status::LoadFailed(e);
        self.failed_at = Some(now);
    }

    /// Saving failed: show the server's error and let the user fix it.
    pub fn save_failed(&mut self, e: String, now: Instant) {
        self.status = Status::Failed(e);
        self.failed_at = Some(now);
    }

    fn editable(&self, i: usize) -> bool {
        self.specs[i].writable()
    }

    /// The checkbox state of a boolean field showing one: its value is one of
    /// the server's two (0 and 1, or false and true) or empty. Any other value
    /// keeps the text field.
    pub fn checkbox(&self, i: usize) -> Option<bool> {
        let (spec, f) = (self.specs.get(i)?, self.fields.get(i)?);
        if spec.input != InputKind::Bool || !spec.writable() || f.editor.is_some() {
            return None;
        }
        match f.line.as_deref()? {
            v if v == spec.bool_text(true) => Some(true),
            v if v == spec.bool_text(false) => Some(false),
            // Adding a row, an empty field means the column's default.
            "" if self.adding() => Some(spec.default.as_deref() == Some(spec.bool_text(true))),
            "" => Some(false),
            _ => None,
        }
    }

    fn adding(&self) -> bool {
        matches!(self.mode, Mode::Insert { .. })
    }

    /// Adding a row: the field holds a value of its own, not the default.
    pub fn uses_value(&self, i: usize) -> bool {
        self.adding()
            && self
                .fields
                .get(i)
                .is_some_and(|f| f.null || !f.text().is_empty())
    }

    /// The popup kind for a field that gets one.
    fn picker_kind(&self, i: usize) -> Option<date_picker::Kind> {
        let spec = self.specs.get(i)?;
        if !spec.writable() || self.fields.get(i)?.editor.is_some() {
            return None;
        }
        match spec.input {
            InputKind::Date => Some(date_picker::Kind::Date),
            InputKind::Time => Some(date_picker::Kind::Time),
            InputKind::DateTime => Some(date_picker::Kind::DateTime),
            InputKind::Text | InputKind::Bool => None,
        }
    }

    /// The open date or time popup.
    pub fn picker(&self) -> Option<&DatePicker> {
        self.picker.as_ref()
    }

    /// Closes the popup; returns whether one was open (Esc closes it first).
    pub fn close_picker(&mut self) -> bool {
        self.picker.take().is_some()
    }

    /// The open popup, for the layer above the dialog.
    pub fn picker_view(&self) -> Option<Element<'_, RowEditorMessage>> {
        let p = self.picker.as_ref()?;
        let name = &self.specs[p.field].name;
        Some(p.view(name, now().date()).map(RowEditorMessage::Picker))
    }

    /// The edit to save, or `None` when there is nothing to save.
    pub fn edit(&self) -> Option<RowEdit> {
        let fields: Vec<_> = self
            .specs
            .iter()
            .zip(self.fields.iter().map(Field::input))
            .collect();
        build_edit(&self.database, &self.table, &self.mode, &fields)
    }

    fn changed(&self, i: usize) -> bool {
        let f = &self.fields[i];
        match self.mode {
            Mode::Edit(_) => self.editable(i) && f.input().changed(),
            Mode::Insert { .. } => false,
        }
    }

    pub fn update(&mut self, message: RowEditorMessage) -> RowEditorAction {
        match message {
            // Editing again after Save takes the confirmation back.
            RowEditorMessage::Line(..)
            | RowEditorMessage::Editor(..)
            | RowEditorMessage::Null(..)
            | RowEditorMessage::Bool(..)
            | RowEditorMessage::UseDefault(..)
                if self.confirming =>
            {
                self.confirming = false;
                return self.update(message);
            }
            RowEditorMessage::Line(i, v) => {
                if let Some(p) = &mut self.picker
                    && p.field == i
                {
                    p.sync(&v);
                }
                if let Some(f) = self.fields.get_mut(i) {
                    f.line = Some(v);
                    f.null = false;
                }
            }
            RowEditorMessage::Bool(i, on) => {
                if let (Some(spec), Some(f)) = (self.specs.get(i), self.fields.get_mut(i)) {
                    f.line = Some(spec.bool_text(on).into());
                    f.null = false;
                }
            }
            RowEditorMessage::UseDefault(i) => {
                if let Some(f) = self.fields.get_mut(i) {
                    f.line = Some(String::new());
                    f.null = false;
                }
            }
            RowEditorMessage::OpenPicker(i) => {
                if let Some(kind) = self.picker_kind(i) {
                    let text = self.fields[i].text();
                    self.picker = Some(DatePicker::open(i, kind, &text, now()));
                }
            }
            RowEditorMessage::Picker(m) => {
                if let Some(p) = &mut self.picker {
                    let field = p.field;
                    let out = p.update(m, now());
                    if let Some(text) = out.text
                        && let Some(f) = self.fields.get_mut(field)
                    {
                        f.line = Some(text);
                        f.null = false;
                        self.confirming = false;
                    }
                    if out.close {
                        self.picker = None;
                    }
                }
            }
            RowEditorMessage::Editor(i, action) => {
                if let Some(f) = self.fields.get_mut(i)
                    && let Some(e) = &mut f.editor
                {
                    let edits = action.is_edit();
                    e.perform(action);
                    if edits {
                        f.null = false;
                    }
                }
            }
            RowEditorMessage::Null(i, null) => {
                let adding = self.adding();
                if let (Some(spec), Some(f)) = (self.specs.get(i), self.fields.get_mut(i)) {
                    f.null = null;
                    // PostgreSQL refuses an empty text for a boolean; write
                    // what the unticked checkbox shows. Adding a row, empty
                    // means the column's default.
                    if !null
                        && !adding
                        && self.dialect == Dialect::Postgres
                        && spec.input == InputKind::Bool
                        && f.line.as_deref() == Some("")
                    {
                        f.line = Some(spec.bool_text(false).into());
                    }
                }
            }
            RowEditorMessage::Save => {
                if matches!(self.status, Status::Ready | Status::Failed(_))
                    && let Some(edit) = self.edit()
                {
                    if self.cautious && !self.confirming {
                        self.confirming = true;
                        return RowEditorAction::None;
                    }
                    self.confirming = false;
                    self.status = Status::Saving;
                    return RowEditorAction::Save(edit);
                }
            }
            RowEditorMessage::Back => self.confirming = false,
            RowEditorMessage::Cancel => return RowEditorAction::Cancel,
        }
        RowEditorAction::None
    }

    /// The dialog, for a row on the connection `on`, in a window of this
    /// height.
    pub fn view(&self, motion: Motion, on: Named, window: f32) -> Element<'_, RowEditorMessage> {
        let title = match &self.mode {
            Mode::Edit(key) => format!("Edit row {}", key.label()),
            Mode::Insert { from: Some(key) } => format!("Duplicate row {}", key.label()),
            Mode::Insert { from: None } => "Add row".to_string(),
        };
        let room = DIALOG_WIDTH - 2.0 * PADDING;
        let title = place::limited(&title, 2, room, style::size::TITLE, style::BOLD);
        let table = format!("{}.{}", self.database, self.table);
        let table = place::limited(&table, 2, room, style::size::SMALL, style::MONO);
        let subtitle = place::on_connection(
            vec![table.style(style::weak_text), text("on")],
            on,
            "",
            room,
        );
        let busy = matches!(self.status, Status::Loading | Status::Saving);

        // In a small window the buttons have to stay in view.
        let fit = FIELDS_FIT.min(window - AROUND_FIELDS);
        let body: Element<'_, RowEditorMessage> = match &self.status {
            Status::Loading => row![anim::spinner(16.0, motion), text("Loading row…")]
                .spacing(8)
                .align_y(Alignment::Center)
                .into(),
            Status::LoadFailed(_) => space().height(0).into(),
            // When the fields don't fit, the list takes the room the title,
            // preview and buttons leave; otherwise it is as tall as it is.
            _ => scrollable(
                column((0..self.specs.len()).map(|i| self.field_view(i)))
                    .spacing(10)
                    .padding(iced::Padding::ZERO.right(14)),
            )
            .height(if self.fields_height() > fit {
                Length::Fill
            } else {
                Length::Shrink
            })
            .into(),
        };

        let shake = motion.shake(self.failed_at, 500);
        let status: Element<'_, RowEditorMessage> = match &self.status {
            Status::LoadFailed(e) | Status::Failed(e) => offset(
                shake,
                container(text(format!("✖ {e}")).style(style::error_text))
                    .padding(8)
                    .width(Fill)
                    .style(style::error_box(1.0 - motion.progress(self.failed_at, 900))),
            ),
            Status::Saving => row![anim::spinner(14.0, motion), text("Saving…")]
                .spacing(8)
                .align_y(Alignment::Center)
                .into(),
            _ => space().height(0).into(),
        };

        let edit = match self.status {
            Status::Ready | Status::Failed(_) => self.edit(),
            _ => None,
        };
        let preview: Element<'_, RowEditorMessage> = match &edit {
            Some(e) => container(scrollable(
                text(self.dialect.preview_sql(e))
                    .font(style::MONO)
                    .size(style::size::SMALL)
                    .style(style::weak_text),
            ))
            .width(Fill)
            .max_height(PREVIEW_MAX_HEIGHT)
            .into(),
            None if matches!(self.mode, Mode::Edit(_))
                && matches!(self.status, Status::Ready | Status::Failed(_)) =>
            {
                text("No changes yet")
                    .size(style::size::SMALL)
                    .style(style::weak_text)
                    .into()
            }
            None => space().height(0).into(),
        };

        let save_label = match self.mode {
            Mode::Edit(_) => "Save",
            Mode::Insert { .. } => "Add row",
        };
        let buttons: Element<'_, RowEditorMessage> = if self.confirming {
            column![
                super::caution_note("You are about to change data. Check the SQL above.".into()),
                row![
                    space().width(Fill),
                    button(text(format!("{save_label} anyway")))
                        .style(style::caution_button)
                        .on_press_maybe(edit.is_some().then_some(RowEditorMessage::Save)),
                    button("Back")
                        .style(style::secondary)
                        .on_press(RowEditorMessage::Back),
                ]
                .spacing(8),
            ]
            .spacing(10)
            .into()
        } else {
            row![
                space().width(Fill),
                button(save_label).on_press_maybe(edit.is_some().then_some(RowEditorMessage::Save)),
                button("Cancel")
                    .style(style::secondary)
                    .on_press(RowEditorMessage::Cancel),
            ]
            .spacing(8)
            .into()
        };

        let form = column![
            column![title, subtitle].spacing(2),
            anim::progress_line(busy, motion),
            body,
            status,
            rule::horizontal(1),
            preview,
            buttons,
        ]
        .spacing(10);

        container(form)
            .padding(PADDING)
            .width(Length::Fixed(DIALOG_WIDTH))
            .max_height(DIALOG_MAX_HEIGHT)
            .style(style::popup)
            .into()
    }

    /// Estimated height of all fields, spacing included.
    fn fields_height(&self) -> f32 {
        let fields: f32 = self
            .fields
            .iter()
            .map(|f| {
                if f.editor.is_some() {
                    EDITOR_FIELD_HEIGHT
                } else {
                    FIELD_HEIGHT
                }
            })
            .sum();
        fields + 10.0 * self.fields.len().saturating_sub(1) as f32
    }

    fn field_view(&self, i: usize) -> Element<'_, RowEditorMessage> {
        let spec = &self.specs[i];
        let f = &self.fields[i];
        let changed = self.changed(i);
        let insert = matches!(self.mode, Mode::Insert { .. });

        let name = text(if spec.is_key {
            format!("🔑 {}", spec.name)
        } else {
            spec.name.clone()
        })
        .font(if changed { style::BOLD } else { style::SANS })
        .style(move |t| {
            if changed {
                style::accent_text(t)
            } else {
                text::Style::default()
            }
        });
        let label = column![
            name,
            // Types like enum(...) have no spaces: break anywhere.
            text(&spec.column_type)
                .size(style::size::SMALL)
                .font(style::MONO)
                .style(style::weak_text)
                .wrapping(text::Wrapping::WordOrGlyph),
        ]
        .width(LABEL_WIDTH);

        let placeholder = if insert {
            if spec.auto_increment {
                "(auto increment)".to_string()
            } else if let Some(d) = &spec.default {
                format!("(default: {d})")
            } else if spec.nullable {
                "(default: NULL)".to_string()
            } else {
                "(no default)".to_string()
            }
        } else if f.null {
            "NULL".to_string()
        } else {
            String::new()
        };

        let input: Element<'_, RowEditorMessage> = if spec.binary {
            let shown = f
                .original
                .clone()
                .unwrap_or_else(|| if insert { String::new() } else { "NULL".into() });
            tooltip(
                container(
                    text(if shown.is_empty() {
                        "(binary, not editable)".to_string()
                    } else {
                        shown
                    })
                    .style(style::weak_text),
                )
                .padding([5, 0])
                .width(Fill),
                tip("Binary columns can't be edited here".to_string()),
                tooltip::Position::Top,
            )
            .into()
        } else if let Some(e) = &f.editor {
            text_editor(e)
                .placeholder(placeholder)
                .on_action(move |a| RowEditorMessage::Editor(i, a))
                .height(Length::Fixed(110.0))
                .font(style::MONO)
                .into()
        } else if let Some(on) = self.checkbox(i) {
            // Unset (NULL, or the default when adding) shows as a note.
            let unset = f.null || f.line.as_deref() == Some("");
            let reset: Element<'_, RowEditorMessage> = if self.uses_value(i) {
                button(text("Use default").size(style::size::SMALL))
                    .style(style::flat)
                    .padding([2, 6])
                    .on_press(RowEditorMessage::UseDefault(i))
                    .into()
            } else {
                space().width(0).into()
            };
            row![
                checkbox(on && !f.null)
                    .on_toggle(move |v| RowEditorMessage::Bool(i, v))
                    .size(16),
                text(if unset { placeholder } else { String::new() })
                    .size(style::size::SMALL)
                    .style(style::weak_text),
                reset,
            ]
            .spacing(8)
            .align_y(Alignment::Center)
            .width(Fill)
            .padding([5, 0])
            .into()
        } else {
            let value = if f.null {
                ""
            } else {
                f.line.as_deref().unwrap_or("")
            };
            let line = text_input(&placeholder, value)
                .on_input(move |v| RowEditorMessage::Line(i, v))
                .on_submit(RowEditorMessage::Save)
                .width(Fill);
            match self.picker_kind(i) {
                Some(kind) => {
                    let hint = match kind {
                        date_picker::Kind::Date => "Pick a date",
                        date_picker::Kind::Time => "Pick a time",
                        date_picker::Kind::DateTime => "Pick a date and time",
                    };
                    row![
                        line,
                        tooltip(
                            button(text("📅").size(style::size::SMALL))
                                .style(style::secondary)
                                .on_press(RowEditorMessage::OpenPicker(i)),
                            tip(hint.to_string()),
                            tooltip::Position::Top,
                        ),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center)
                    .into()
                }
                None => line.into(),
            }
        };

        let null: Element<'_, RowEditorMessage> = if spec.nullable && !spec.binary {
            checkbox(f.null)
                .label("NULL")
                .on_toggle(move |v| RowEditorMessage::Null(i, v))
                .size(14)
                .into()
        } else {
            space().width(Length::Fixed(58.0)).into()
        };

        row![label, input, null]
            .spacing(12)
            .align_y(if f.editor.is_some() {
                Alignment::Start
            } else {
                Alignment::Center
            })
            .into()
    }
}

fn now() -> jiff::civil::DateTime {
    jiff::ZonedDateTime::now().datetime()
}

/// Shifts content horizontally (negative = left) without changing its size.
fn offset<'a>(
    dx: f32,
    content: impl Into<Element<'a, RowEditorMessage>>,
) -> Element<'a, RowEditorMessage> {
    if dx.abs() < 0.01 {
        return content.into();
    }
    iced::widget::float(content)
        .translate(move |_, _| iced::Vector::new(dx, 0.0))
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(name: &str, nullable: bool) -> FieldSpec {
        FieldSpec {
            name: name.into(),
            column_type: "varchar(50)".into(),
            nullable,
            is_key: name == "id",
            auto_increment: name == "id",
            default: None,
            binary: false,
            long_text: false,
            input: InputKind::Text,
            dialect: Dialect::MySql,
        }
    }

    fn editor(mode: Mode) -> RowEditor {
        let mut e = RowEditor::with_specs(
            1,
            "d".into(),
            "t".into(),
            Dialect::MySql,
            vec![spec("id", false), spec("name", false), spec("email", true)],
            mode,
        );
        if e.fetch_key().is_some() {
            e.loaded(
                Ok(vec![
                    Cell::Text("7".into()),
                    Cell::Text("Ada".into()),
                    Cell::Null,
                ]),
                Instant::now(),
            );
        }
        e
    }

    fn key() -> RowKey {
        RowKey(vec![("id".into(), "7".into())])
    }

    #[test]
    fn update_contains_only_changed_fields() {
        let mut e = editor(Mode::Edit(key()));
        assert_eq!(e.edit(), None);
        e.update(RowEditorMessage::Line(1, "Grace".into()));
        let Some(RowEdit::Update { set, key: k, .. }) = e.edit() else {
            panic!("expected an update")
        };
        assert_eq!(k, key());
        assert_eq!(set, [("name".into(), EditValue::Text("Grace".into()))]);
    }

    #[test]
    fn insert_skips_empty_fields() {
        let mut e = editor(Mode::Insert { from: None });
        e.update(RowEditorMessage::Line(1, "Linus".into()));
        let Some(RowEdit::Insert { values, .. }) = e.edit() else {
            panic!("expected an insert")
        };
        assert_eq!(values, [("name".into(), EditValue::Text("Linus".into()))]);
    }

    #[test]
    fn duplicate_leaves_auto_increment_empty() {
        let e = editor(Mode::Insert { from: Some(key()) });
        let Some(RowEdit::Insert { values, .. }) = e.edit() else {
            panic!("expected an insert")
        };
        assert_eq!(
            values,
            [
                ("name".into(), EditValue::Text("Ada".into())),
                ("email".into(), EditValue::Null)
            ]
        );
    }

    #[test]
    fn null_checkbox_wins_over_text() {
        let mut e = editor(Mode::Edit(key()));
        e.update(RowEditorMessage::Line(2, "a@b.c".into()));
        e.update(RowEditorMessage::Null(2, true));
        assert_eq!(e.edit(), None, "back to NULL = unchanged");
        e.update(RowEditorMessage::Null(2, false));
        let Some(RowEdit::Update { set, .. }) = e.edit() else {
            panic!("expected an update")
        };
        assert_eq!(set, [("email".into(), EditValue::Text("a@b.c".into()))]);
    }

    #[test]
    fn cautious_connection_asks_before_saving() {
        let mut e = editor(Mode::Insert { from: None }).with_caution(true);
        e.update(RowEditorMessage::Line(1, "Bob".into()));
        assert!(matches!(
            e.update(RowEditorMessage::Save),
            RowEditorAction::None
        ));
        assert!(e.confirming);
        // Editing again takes the confirmation back.
        e.update(RowEditorMessage::Line(1, "Bobby".into()));
        assert!(!e.confirming);
        assert!(matches!(
            e.update(RowEditorMessage::Save),
            RowEditorAction::None
        ));
        e.update(RowEditorMessage::Back);
        assert!(!e.confirming);
        e.update(RowEditorMessage::Save);
        assert!(matches!(
            e.update(RowEditorMessage::Save),
            RowEditorAction::Save(RowEdit::Insert { .. })
        ));
    }

    fn typed(name: &str, input: InputKind) -> FieldSpec {
        FieldSpec {
            input,
            nullable: true,
            ..spec(name, true)
        }
    }

    /// An edit dialog for `id`, a boolean `ok` and a datetime `at`.
    fn typed_editor(ok: &str, at: Cell) -> RowEditor {
        let mut e = RowEditor::with_specs(
            1,
            "d".into(),
            "t".into(),
            Dialect::MySql,
            vec![
                spec("id", false),
                typed("ok", InputKind::Bool),
                typed("at", InputKind::DateTime),
            ],
            Mode::Edit(key()),
        );
        e.loaded(
            Ok(vec![Cell::Text("7".into()), Cell::Text(ok.into()), at]),
            Instant::now(),
        );
        e
    }

    fn set(e: &RowEditor) -> Vec<(String, EditValue)> {
        match e.edit() {
            Some(RowEdit::Update { set, .. }) => set,
            other => panic!("expected an update, got {other:?}"),
        }
    }

    #[test]
    fn a_boolean_gets_a_checkbox_that_writes_0_or_1() {
        let mut e = typed_editor("0", Cell::Null);
        assert_eq!(e.checkbox(1), Some(false));
        e.update(RowEditorMessage::Bool(1, true));
        assert_eq!(e.checkbox(1), Some(true));
        assert_eq!(set(&e), [("ok".into(), EditValue::Text("1".into()))]);
        e.update(RowEditorMessage::Bool(1, false));
        assert_eq!(e.edit(), None, "back to 0 = unchanged");
    }

    #[test]
    fn adding_a_row_shows_a_booleans_default_and_can_return_to_it() {
        let mut flag = typed("active", InputKind::Bool);
        flag.default = Some("1".into());
        let mut e = RowEditor::with_specs(
            1,
            "d".into(),
            "t".into(),
            Dialect::MySql,
            vec![flag],
            Mode::Insert { from: None },
        );
        assert_eq!(e.checkbox(0), Some(true), "unset shows the default");
        assert!(!e.uses_value(0));
        e.update(RowEditorMessage::Bool(0, false));
        let Some(RowEdit::Insert { values, .. }) = e.edit() else {
            panic!("expected an insert")
        };
        assert_eq!(values, [("active".into(), EditValue::Text("0".into()))]);
        assert!(e.uses_value(0));
        e.update(RowEditorMessage::UseDefault(0));
        assert!(!e.uses_value(0));
        assert_eq!(e.checkbox(0), Some(true));
    }

    /// A column called `c`.
    fn column(column_type: &str, default: Option<&str>) -> ColumnInfo {
        ColumnInfo {
            name: "c".into(),
            column_type: column_type.into(),
            nullable: true,
            key: String::new(),
            default: default.map(str::to_string),
            extra: String::new(),
            comment: String::new(),
        }
    }

    fn postgres_editor(column: ColumnInfo, mode: Mode) -> RowEditor {
        RowEditor::new(
            1,
            "s".into(),
            "t".into(),
            Dialect::Postgres,
            &[column],
            mode,
        )
    }

    #[test]
    fn a_postgres_boolean_writes_true_or_false() {
        let mut e = postgres_editor(column("boolean", None), Mode::Edit(key()));
        e.loaded(Ok(vec![Cell::Text("false".into())]), Instant::now());
        assert_eq!(e.checkbox(0), Some(false));
        e.update(RowEditorMessage::Bool(0, true));
        assert_eq!(e.checkbox(0), Some(true));
        assert_eq!(set(&e), [("c".into(), EditValue::Text("true".into()))]);
        e.update(RowEditorMessage::Bool(0, false));
        assert_eq!(e.edit(), None, "back to false = unchanged");
    }

    #[test]
    fn a_new_postgres_row_shows_a_booleans_default() {
        for (default, on) in [(Some("true"), true), (Some("false"), false), (None, false)] {
            let e = postgres_editor(column("boolean", default), Mode::Insert { from: None });
            assert_eq!(e.checkbox(0), Some(on), "{default:?}");
        }
    }

    /// A domain over `bytea` has a type name of its own; only the value
    /// tells that it is binary.
    #[test]
    fn a_binary_value_is_never_written_whatever_its_type() {
        let blob = || Cell::Binary {
            len: 3,
            preview: "0xDEAD01".into(),
        };
        for ty in ["blob3", "text"] {
            let mut e = postgres_editor(column(ty, None), Mode::Edit(key()));
            e.loaded(Ok(vec![blob()]), Instant::now());
            e.update(RowEditorMessage::Line(0, "x".into()));
            assert_eq!(e.edit(), None, "edit {ty}");

            let mut e = postgres_editor(column(ty, None), Mode::Insert { from: Some(key()) });
            e.loaded(Ok(vec![blob()]), Instant::now());
            let Some(RowEdit::Insert { values, .. }) = e.edit() else {
                panic!("expected an insert")
            };
            assert_eq!(values, [], "duplicate {ty}");
        }
    }

    #[test]
    fn a_postgres_boolean_that_is_no_longer_null_is_false() {
        let mut e = postgres_editor(column("boolean", None), Mode::Edit(key()));
        e.loaded(Ok(vec![Cell::Null]), Instant::now());
        e.update(RowEditorMessage::Null(0, false));
        assert_eq!(e.checkbox(0), Some(false));
        assert_eq!(set(&e), [("c".into(), EditValue::Text("false".into()))]);
        e.update(RowEditorMessage::Null(0, true));
        assert_eq!(e.edit(), None, "back to NULL = unchanged");

        // A value it already had comes back.
        let mut e = postgres_editor(column("boolean", None), Mode::Edit(key()));
        e.loaded(Ok(vec![Cell::Text("true".into())]), Instant::now());
        e.update(RowEditorMessage::Null(0, true));
        e.update(RowEditorMessage::Null(0, false));
        assert_eq!(e.edit(), None);

        // Adding a row, empty still means the default.
        let mut e = postgres_editor(column("boolean", Some("true")), Mode::Insert { from: None });
        e.update(RowEditorMessage::Null(0, true));
        e.update(RowEditorMessage::Null(0, false));
        assert!(!e.uses_value(0));
        assert_eq!(e.checkbox(0), Some(true));
    }

    #[test]
    fn a_mysql_boolean_that_is_no_longer_null_stays_empty() {
        let mut e = RowEditor::new(
            1,
            "d".into(),
            "t".into(),
            Dialect::MySql,
            &[column("tinyint(1)", None)],
            Mode::Edit(key()),
        );
        e.loaded(Ok(vec![Cell::Null]), Instant::now());
        e.update(RowEditorMessage::Null(0, false));
        assert_eq!(set(&e), [("c".into(), EditValue::Text("".into()))]);
    }

    #[test]
    fn a_time_zone_survives_editing() {
        let mut e = postgres_editor(column("timestamp with time zone", None), Mode::Edit(key()));
        e.loaded(
            Ok(vec![Cell::Text("2026-12-23 14:05:00+01".into())]),
            Instant::now(),
        );
        e.update(RowEditorMessage::OpenPicker(0));
        assert!(e.picker().is_none());
        e.update(RowEditorMessage::Line(0, "2026-12-24 14:05:00+01".into()));
        assert_eq!(
            set(&e),
            [("c".into(), EditValue::Text("2026-12-24 14:05:00+01".into()))]
        );
    }

    #[test]
    fn a_boolean_holding_another_value_keeps_the_text_field() {
        let e = typed_editor("2", Cell::Null);
        assert_eq!(e.checkbox(1), None);
        assert_eq!(e.checkbox(2), None, "not a boolean");
    }

    #[test]
    fn the_picker_writes_into_the_field() {
        let mut e = typed_editor("0", Cell::Text("2025-02-03 04:05:06".into()));
        e.update(RowEditorMessage::OpenPicker(2));
        assert_eq!(e.picker().map(|p| p.field), Some(2));
        e.update(RowEditorMessage::Picker(PickerMessage::Day(
            jiff::civil::date(2025, 2, 14),
        )));
        assert_eq!(
            set(&e),
            [("at".into(), EditValue::Text("2025-02-14 04:05:06".into()))]
        );
        e.update(RowEditorMessage::Picker(PickerMessage::Done));
        assert!(e.picker().is_none());
    }

    #[test]
    fn picking_for_a_null_field_clears_null() {
        let mut e = typed_editor("0", Cell::Null);
        e.update(RowEditorMessage::OpenPicker(2));
        e.update(RowEditorMessage::Picker(PickerMessage::Day(
            jiff::civil::date(2026, 1, 2),
        )));
        assert_eq!(
            set(&e),
            [("at".into(), EditValue::Text("2026-01-02 00:00:00".into()))]
        );
    }

    #[test]
    fn typing_in_the_field_moves_the_open_picker() {
        let mut e = typed_editor("0", Cell::Null);
        e.update(RowEditorMessage::OpenPicker(2));
        e.update(RowEditorMessage::Line(2, "2024-07-01 08:30:00".into()));
        assert_eq!(e.picker().unwrap().month_label(), "July 2024");
    }

    #[test]
    fn only_date_and_time_fields_open_a_picker() {
        let mut e = typed_editor("0", Cell::Null);
        e.update(RowEditorMessage::OpenPicker(1));
        assert!(e.picker().is_none());
    }

    #[test]
    fn escape_closes_the_picker_first() {
        let mut e = typed_editor("0", Cell::Null);
        assert!(!e.close_picker());
        e.update(RowEditorMessage::OpenPicker(2));
        assert!(e.close_picker());
        assert!(e.picker().is_none());
    }

    /// A table with many columns still shows Save and Cancel.
    #[test]
    fn buttons_stay_visible_with_many_columns() {
        let specs: Vec<FieldSpec> = (0..40)
            .map(|i| spec(&if i == 0 { "id".into() } else { format!("c{i}") }, true))
            .collect();
        let mut e = RowEditor::with_specs(
            1,
            "d".into(),
            "t".into(),
            Dialect::MySql,
            specs,
            Mode::Edit(key()),
        );
        e.loaded(
            Ok((0..40).map(|i| Cell::Text(i.to_string())).collect()),
            Instant::now(),
        );
        let view = iced::widget::center(e.view(Motion::new(false), Named::default(), 800.0));
        let mut ui =
            iced_test::Simulator::with_size(crate::ui::style::settings(), (1280.0, 800.0), view);
        for label in ["Save", "Cancel"] {
            let bounds = ui
                .find(label)
                .unwrap_or_else(|_| panic!("{label} not found"))
                .visible_bounds()
                .unwrap_or_else(|| panic!("{label} not visible"));
            assert!(
                bounds.height > 10.0 && bounds.y + bounds.height <= 800.0,
                "{label} at {bounds:?}"
            );
        }
    }
}
