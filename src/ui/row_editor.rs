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

use crate::db::mysql::preview_sql;
use crate::db::{Cell, ColumnInfo, EditValue, RowEdit, RowKey};
use crate::ui::anim::{self, Motion};
use crate::ui::navigator::tip;
use crate::ui::style;
use crate::worker::TabId;

/// What the dialog does with the row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Mode {
    Edit(RowKey),
    /// A new row; `from` is the key of the row it copies, if any.
    Insert {
        from: Option<RowKey>,
    },
}

/// What the dialog knows about a column.
#[derive(Clone, Debug)]
pub struct FieldSpec {
    pub name: String,
    pub column_type: String,
    pub nullable: bool,
    pub is_key: bool,
    pub auto_increment: bool,
    pub default: Option<String>,
    /// BLOB-like columns are shown but never written.
    pub binary: bool,
    /// Long text types get a multi-line editor.
    pub long_text: bool,
}

impl FieldSpec {
    pub fn from_column(c: &ColumnInfo) -> Self {
        let ty = c.column_type.to_ascii_lowercase();
        let binary = [
            "blob",
            "binary",
            "geometry",
            "point",
            "linestring",
            "polygon",
        ]
        .iter()
        .any(|t| ty.contains(t));
        Self {
            name: c.name.clone(),
            column_type: c.column_type.clone(),
            nullable: c.nullable,
            is_key: c.key == "PRI",
            auto_increment: c.extra.to_ascii_lowercase().contains("auto_increment"),
            default: c.default.clone(),
            binary,
            long_text: !binary && (ty.contains("text") || ty == "json"),
        }
    }
}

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
    specs: Vec<FieldSpec>,
    fields: Vec<Field>,
    pub status: Status,
    /// When the last error appeared (it shakes).
    pub failed_at: Option<Instant>,
    /// Name of a cautious connection: saving asks for confirmation first.
    cautious: Option<String>,
    /// Save was pressed on a cautious connection; waiting for "Save anyway".
    confirming: bool,
}

#[derive(Debug, Clone)]
pub enum RowEditorMessage {
    Line(usize, String),
    Editor(usize, text_editor::Action),
    Null(usize, bool),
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
const PREVIEW_MAX_HEIGHT: f32 = 90.0;
/// Rough height of one field: name and type next to an input, or a
/// multi-line editor.
const FIELD_HEIGHT: f32 = 42.0;
const EDITOR_FIELD_HEIGHT: f32 = 110.0;

impl RowEditor {
    pub fn new(
        tab: TabId,
        database: String,
        table: String,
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
            specs,
            fields,
            status: if loading {
                Status::Loading
            } else {
                Status::Ready
            },
            failed_at: None,
            cautious: None,
            confirming: false,
        }
    }

    /// Asks for confirmation before saving, naming the connection.
    pub fn with_caution(mut self, connection: Option<String>) -> Self {
        self.cautious = connection;
        self
    }

    /// The key of the row to fetch before the dialog is usable, if any.
    pub fn fetch_key(&self) -> Option<&RowKey> {
        match &self.mode {
            Mode::Edit(key) | Mode::Insert { from: Some(key) } => Some(key),
            Mode::Insert { from: None } => None,
        }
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
        for ((field, spec), cell) in self.fields.iter_mut().zip(&self.specs).zip(cells) {
            let original = match cell {
                Cell::Null => None,
                Cell::Text(s) => Some(s),
                Cell::Binary { len, .. } => Some(format!("[BLOB {len} bytes]")),
            };
            // A copy gets a fresh auto-increment value and leaves binary data out.
            if duplicate && (spec.auto_increment || spec.binary) {
                continue;
            }
            let value = original.clone().unwrap_or_default();
            field.null = original.is_none();
            if spec.long_text || value.contains('\n') {
                field.line = None;
                field.editor = Some(text_editor::Content::with_text(&value));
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
        !self.specs[i].binary
    }

    /// The edit to save, or `None` when there is nothing to save.
    pub fn edit(&self) -> Option<RowEdit> {
        let fields = self
            .specs
            .iter()
            .zip(&self.fields)
            .enumerate()
            .filter(|(i, _)| self.editable(*i))
            .map(|(_, f)| f);
        match &self.mode {
            Mode::Edit(key) => {
                let set: Vec<_> = fields
                    .filter(|(_, f)| f.value() != f.original_value())
                    .map(|(s, f)| (s.name.clone(), f.value()))
                    .collect();
                (!set.is_empty()).then(|| RowEdit::Update {
                    database: self.database.clone(),
                    table: self.table.clone(),
                    key: key.clone(),
                    set,
                })
            }
            Mode::Insert { .. } => {
                // An empty field means "use the column default".
                let values = fields
                    .filter(|(_, f)| f.null || !f.text().is_empty())
                    .map(|(s, f)| (s.name.clone(), f.value()))
                    .collect();
                Some(RowEdit::Insert {
                    database: self.database.clone(),
                    table: self.table.clone(),
                    values,
                })
            }
        }
    }

    fn changed(&self, i: usize) -> bool {
        let f = &self.fields[i];
        match self.mode {
            Mode::Edit(_) => self.editable(i) && f.value() != f.original_value(),
            Mode::Insert { .. } => false,
        }
    }

    pub fn update(&mut self, message: RowEditorMessage) -> RowEditorAction {
        match message {
            // Editing again after Save takes the confirmation back.
            RowEditorMessage::Line(..)
            | RowEditorMessage::Editor(..)
            | RowEditorMessage::Null(..)
                if self.confirming =>
            {
                self.confirming = false;
                return self.update(message);
            }
            RowEditorMessage::Line(i, v) => {
                if let Some(f) = self.fields.get_mut(i) {
                    f.line = Some(v);
                    f.null = false;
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
                if let Some(f) = self.fields.get_mut(i) {
                    f.null = null;
                }
            }
            RowEditorMessage::Save => {
                if matches!(self.status, Status::Ready | Status::Failed(_))
                    && let Some(edit) = self.edit()
                {
                    if self.cautious.is_some() && !self.confirming {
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

    pub fn view(&self, motion: Motion) -> Element<'_, RowEditorMessage> {
        let title = match &self.mode {
            Mode::Edit(key) => format!("Edit row {}", key.label()),
            Mode::Insert { from: Some(key) } => format!("Duplicate row {}", key.label()),
            Mode::Insert { from: None } => "Add row".to_string(),
        };
        let subtitle = text(format!("{}.{}", self.database, self.table))
            .size(style::size::SMALL)
            .font(style::MONO)
            .style(style::weak_text);
        let busy = matches!(self.status, Status::Loading | Status::Saving);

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
            .height(if self.fields_height() > FIELDS_FIT {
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
                text(preview_sql(e))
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
        let buttons: Element<'_, RowEditorMessage> = match (&self.cautious, self.confirming) {
            (Some(name), true) => column![
                container(
                    text(format!(
                        "⚠ You are about to change data on {name}. Check the SQL above."
                    ))
                    .style(style::caution_text),
                )
                .padding(8)
                .width(Fill)
                .style(style::caution_box),
                row![
                    space().width(Fill),
                    button(text(format!("{save_label} anyway")))
                        .style(style::caution_button)
                        .on_press_maybe(edit.is_some().then_some(RowEditorMessage::Save)),
                    button("Back")
                        .style(button::secondary)
                        .on_press(RowEditorMessage::Back),
                ]
                .spacing(8),
            ]
            .spacing(10)
            .into(),
            _ => row![
                space().width(Fill),
                button(save_label).on_press_maybe(edit.is_some().then_some(RowEditorMessage::Save)),
                button("Cancel")
                    .style(button::secondary)
                    .on_press(RowEditorMessage::Cancel),
            ]
            .spacing(8)
            .into(),
        };

        let form = column![
            column![
                text(title).size(style::size::TITLE).font(style::BOLD),
                subtitle
            ]
            .spacing(2),
            anim::progress_line(busy, motion),
            body,
            status,
            rule::horizontal(1),
            preview,
            buttons,
        ]
        .spacing(10);

        container(form)
            .padding(16)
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
        } else {
            let value = if f.null {
                ""
            } else {
                f.line.as_deref().unwrap_or("")
            };
            text_input(&placeholder, value)
                .on_input(move |v| RowEditorMessage::Line(i, v))
                .on_submit(RowEditorMessage::Save)
                .width(Fill)
                .into()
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
        }
    }

    fn editor(mode: Mode) -> RowEditor {
        let mut e = RowEditor::new(
            1,
            "d".into(),
            "t".into(),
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
        let mut e = editor(Mode::Insert { from: None }).with_caution(Some("Prod".into()));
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

    /// A table with many columns still shows Save and Cancel.
    #[test]
    fn buttons_stay_visible_with_many_columns() {
        let specs: Vec<FieldSpec> = (0..40)
            .map(|i| spec(&if i == 0 { "id".into() } else { format!("c{i}") }, true))
            .collect();
        let mut e = RowEditor::new(1, "d".into(), "t".into(), specs, Mode::Edit(key()));
        e.loaded(
            Ok((0..40).map(|i| Cell::Text(i.to_string())).collect()),
            Instant::now(),
        );
        let view = iced::widget::center(e.view(Motion::new(false)));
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
