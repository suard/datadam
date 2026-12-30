//! Dialog to edit, add or duplicate one table row.
//!
//! Editing and duplicating start by fetching the row again by its primary
//! key, untruncated, so a long value is never written back cut short.

use std::ops::RangeInclusive;
use std::sync::Arc;
use std::time::Instant;

use iced::advanced::text::editor::{LineEnding, Position};
use iced::advanced::widget::Id;
use iced::widget::text_editor::{Action, Binding, Content, Edit};
use iced::widget::{
    button, checkbox, column, container, row, rule, scrollable, space, text, text_editor,
    text_input, tooltip,
};
use iced::{Alignment, Element, Fill, Length};

use crate::app::edit_history::{EditHistory, MAX_MOVED, inserts, lines_moved_in};
use crate::ui::anim::{self, Motion};
use crate::ui::date_picker::{self, DatePicker, PickerMessage};
use crate::ui::fill::{self, AT_ONCE, Fill as Filling, PER_UPDATE, Room, Then, filling};
use crate::ui::format::thousands;
use crate::ui::navigator::tip;
use crate::ui::place::{self, Named};
use crate::ui::style;
use crate::worker::TabId;
use datadam_core::domain::{Cell, ColumnInfo, Dialect, EditValue, RowEdit, RowKey};
use datadam_core::usecase::rows::{FieldInput, build_edit};

pub use datadam_core::usecase::rows::{FieldSpec, InputKind, Mode};

/// The most characters of a value that the preview shows.
const SHOWN: usize = 200;

/// From more bytes on, a value of one line gets the large editor. The field for one line
/// lays out all of its text after each key and copies it in every frame: at 4 kB
/// that takes 3 ms, at 8 kB 5 to 6.
const ONE_LINE: usize = 4 * 1024;

struct Field {
    /// Single-line value, or `None` when the multi-line editor holds it.
    line: Option<String>,
    editor: Option<Content>,
    /// What is not in the editor yet. Until it is, the field keeps its value.
    fill: Option<Filling>,
    /// The editor holds a value of one line, only because it is long. No line break
    /// goes in, and Enter saves.
    one_line: bool,
    null: bool,
    /// The loaded value (edit mode): `None` = NULL. Binary cells show this label.
    original: Option<Arc<String>>,
    /// The text in the editor was edited.
    edited: bool,
    /// How many characters the text has.
    chars: usize,
    /// The text as the preview shows it.
    shown: String,
    /// The value is another than the loaded one.
    changed: bool,
}

impl Field {
    fn blank(long_text: bool) -> Self {
        Self {
            line: (!long_text).then(String::new),
            editor: long_text.then(Content::new),
            fill: None,
            one_line: false,
            null: false,
            original: None,
            edited: false,
            chars: 0,
            shown: String::new(),
            changed: false,
        }
    }

    /// Fills a field of a new dialog with the loaded value. What does not fit in the
    /// `room` follows later.
    fn load(&mut self, spec: &FieldSpec, value: Arc<String>, room: &mut Room) {
        let breaks = value.contains('\n');
        if !spec.writable() {
            // Only shown, and never with an editor.
            (self.line, self.editor) = (Some(String::new()), None);
            self.shown = shortened(value.chars().take(SHOWN).collect(), value.chars().count());
        } else if spec.long_text || breaks || value.len() > ONE_LINE {
            let (content, fill) = fill::filled_within(value.clone(), room);
            let there = fill.as_ref().map_or(&**value, Filling::done);
            self.chars = there.chars().count();
            self.one_line = !spec.long_text && !value.contains(['\n', '\r']);
            (self.line, self.editor) = (None, Some(content));
            self.fill = fill;
        } else {
            (self.line, self.editor) = (Some(value.to_string()), None);
        }
    }

    /// What an action does here. `None`: nothing.
    fn allowed(&self, action: Action) -> Option<Action> {
        if !self.one_line {
            return Some(action);
        }
        // As the field for one line does it.
        match action {
            Action::Edit(Edit::Enter) => None,
            Action::Edit(Edit::Insert(c)) if c.is_control() => None,
            Action::Edit(Edit::Paste(text)) if text.contains(char::is_control) => {
                let text = text.chars().filter(|c| !c.is_control()).collect::<String>();
                Some(Action::Edit(Edit::Paste(text.into())))
            }
            action => Some(action),
        }
    }

    /// All of it: only to save.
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

    fn shown_value(&self) -> EditValue {
        if self.null {
            EditValue::Null
        } else {
            EditValue::Text(self.shown.clone())
        }
    }

    fn set_line(&mut self, value: String) {
        self.line = Some(value);
        self.null = false;
    }

    /// Performs an edit in the multi-line editor. Gives the editor that another one
    /// replaced, if any: to free it can take long.
    fn edit(&mut self, action: Action) -> Option<Content> {
        let content = self.editor.as_mut()?;
        self.edited = true;
        self.null = false;
        let anew = match &action {
            Action::Edit(edit) => {
                inserts(edit).filter(|with| lines_moved_in(content, with) > MAX_MOVED)
            }
            _ => None,
        };
        if let Some(with) = anew {
            let old = if all_selected(content) {
                let with = match &action {
                    Action::Edit(Edit::Paste(text)) => text.clone(),
                    _ => Arc::new(with.into_owned()),
                };
                let (old, fill) = fill::refill(content, with, Then::Stay);
                self.fill = fill;
                Some(old)
            } else {
                let mut history = EditHistory::new(content.text());
                self.fill = history.perform(content, action);
                history.old
            };
            self.chars = chars_in(content, 0..=content.line_count());
            return old;
        }
        // Counts only the lines that can change, and one at each side.
        let cursor = content.cursor();
        let (a, b) = (cursor.position, cursor.selection.unwrap_or(cursor.position));
        let from = a.line.min(b.line).saturating_sub(1);
        let to = a.line.max(b.line) + 1;
        let (lines, before) = (content.line_count(), chars_in(content, from..=to));
        match action {
            Action::Edit(Edit::Paste(text)) => {
                self.fill = fill::fill(content, text, Then::Stay);
            }
            action => content.perform(action),
        }
        let to = (to + content.line_count()).saturating_sub(lines);
        self.chars = self.chars + chars_in(content, from..=to) - before;
        None
    }

    /// Puts more in the editor, as far as there is room.
    fn go_on(&mut self, room: &mut Room) {
        let (Some(fill), Some(content)) = (&mut self.fill, &mut self.editor) else {
            return;
        };
        let before = fill.done().len();
        let complete = fill.go_on_within(content, room);
        self.chars += fill.done()[before..].chars().count();
        if complete {
            self.fill = None;
        }
    }

    /// Works out what the preview shows of the text.
    fn show(&mut self) {
        if let Some(line) = &self.line {
            self.chars = line.chars().count();
        }
        let start = match (&self.line, &self.editor) {
            (Some(line), _) => line.chars().take(SHOWN).collect(),
            (None, Some(content)) => first_chars(content, SHOWN),
            (None, None) => String::new(),
        };
        self.shown = shortened(start, self.chars);
    }

    fn is_changed(&self) -> bool {
        let Some(original) = &self.original else {
            return !self.null;
        };
        if self.null {
            return true;
        }
        match (&self.line, &self.editor) {
            (Some(line), _) => *line != **original,
            (None, Some(_)) if !self.edited => false,
            // To compare a large one takes long. Writing the same does no harm.
            (None, Some(_)) if original.len() > PER_UPDATE => true,
            // Only what is as long is worth the copy.
            (None, Some(content)) => {
                self.chars != original.chars().count() || content.text() != **original
            }
            (None, None) => !original.is_empty(),
        }
    }
}

/// A value of so many characters, of which this is the start.
fn shortened(start: String, chars: usize) -> String {
    if chars > SHOWN {
        format!("{start}… ({} characters)", thousands(chars as u64))
    } else {
        start
    }
}

fn all_selected(content: &Content) -> bool {
    let cursor = content.cursor();
    let last = content.line_count().saturating_sub(1);
    let end = Position {
        line: last,
        column: content.line(last).map_or(0, |line| line.text.len()),
    };
    let start = Position { line: 0, column: 0 };
    cursor.selection.is_some_and(|anchor| {
        let ends = [anchor, cursor.position];
        ends == [start, end] || ends == [end, start]
    })
}

/// What ends this line in `content.text()`.
fn ending(content: &Content, line: usize, ending: LineEnding) -> &'static str {
    if line + 1 >= content.line_count() {
        ""
    } else if ending == LineEnding::None {
        LineEnding::default().as_str()
    } else {
        ending.as_str()
    }
}

/// How many characters these lines have in `content.text()`, as far as they are there.
fn chars_in(content: &Content, lines: RangeInclusive<usize>) -> usize {
    lines
        .map_while(|i| {
            let line = content.line(i)?;
            Some(line.text.chars().count() + ending(content, i, line.ending).len())
        })
        .sum()
}

/// The start of `content.text()`.
fn first_chars(content: &Content, most: usize) -> String {
    let mut start = String::new();
    let mut left = most;
    for i in 0..content.line_count() {
        let Some(line) = content.line(i) else { break };
        let ending = ending(content, i, line.ending);
        for c in line.text.chars().chain(ending.chars()).take(left) {
            start.push(c);
            left -= 1;
        }
        if left == 0 {
            break;
        }
    }
    start
}

/// How much of `text` the next frame lays out at most: what is in view.
fn in_view(text: &str) -> usize {
    const LINES: usize = 8;
    let start = &text.as_bytes()[..text.len().min(AT_ONCE)];
    let mut ends = start.iter().enumerate().filter(|(_, b)| **b == b'\n');
    ends.nth(LINES - 1).map_or(start.len(), |(at, _)| at)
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
    /// Of all that were opened. The answer with the row has it too.
    pub number: u64,
    pub tab: TabId,
    pub database: String,
    pub table: String,
    pub mode: Mode,
    /// Whose SQL the preview shows.
    dialect: Dialect,
    specs: Vec<FieldSpec>,
    fields: Vec<Field>,
    pub status: Status,
    /// The answer with the row is there.
    fetched: bool,
    /// See [`RowEditor::preview`].
    preview: Option<String>,
    /// Editors that others replaced, for a thread that frees them.
    pub old: Vec<Content>,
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
    Editor(usize, Action),
    /// More of the text with this id can go into a field.
    GoOnFilling(usize, Id),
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
        let fields = specs.iter().map(|s| Field::blank(s.long_text)).collect();
        let mut editor = Self {
            number: 0,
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
            fetched: false,
            preview: None,
            old: Vec::new(),
            failed_at: None,
            cautious: false,
            confirming: false,
            picker: None,
            picker_opened: None,
        };
        editor.make_preview();
        editor
    }

    /// Asks for confirmation before saving.
    pub fn with_caution(mut self, cautious: bool) -> Self {
        self.cautious = cautious;
        self
    }

    pub fn with_number(mut self, number: u64) -> Self {
        self.number = number;
        self
    }

    /// The key of the row to fetch before the dialog is usable, if any.
    pub fn fetch_key(&self) -> Option<&RowKey> {
        self.mode.fetch_key()
    }

    /// Fills the fields with the fetched row. Large values follow in pieces: see
    /// [`RowEditor::next_fill`]. Does nothing when the row is already there.
    pub fn loaded(&mut self, result: Result<Vec<Cell>, String>, now: Instant) {
        if self.fetched {
            return;
        }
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
        self.fetched = true;
        self.status = Status::Loading;
        let duplicate = matches!(self.mode, Mode::Insert { .. });
        let mut room = Room::at_once();
        for ((field, spec), cell) in self.fields.iter_mut().zip(&mut self.specs).zip(cells) {
            // A PostgreSQL domain over `bytea` has a name of its own, so there
            // the value decides too. Its label must never be written back.
            if self.dialect == Dialect::Postgres && matches!(cell, Cell::Binary { .. }) {
                spec.binary = true;
            }
            let original = match cell {
                Cell::Null => None,
                Cell::Text(s) => Some(Arc::new(s)),
                Cell::Binary { len, .. } => Some(Arc::new(format!("[BLOB {len} bytes]"))),
            };
            if !spec.writable() {
                // It can have an editor, which it was given for its type.
                *field = Field::blank(false);
            }
            // A copy gets a fresh auto-increment value and leaves binary data out.
            if duplicate && spec.skipped_in_copy() {
                continue;
            }
            field.null = original.is_none();
            field.load(spec, original.clone().unwrap_or_default(), &mut room);
            if !duplicate {
                field.original = original;
            }
        }
        // While it still loads this is worked out field by field: see `go_on_filling`.
        for i in 0..self.fields.len() {
            self.work_out(i);
        }
        self.finish_loading();
    }

    fn finish_loading(&mut self) {
        if self.next_fill().is_none() {
            if matches!(self.status, Status::Loading) {
                self.status = Status::Ready;
            }
            self.make_preview();
        }
    }

    /// The field that text goes into now, one at a time.
    pub fn next_fill(&self) -> Option<(usize, &Filling)> {
        let mut fields = self.fields.iter().enumerate();
        fields.find_map(|(i, f)| Some((i, f.fill.as_ref()?)))
    }

    /// Puts more text in the fields, starting with this one.
    fn go_on_filling(&mut self, i: usize, id: &Id) {
        let Some((next, fill)) = self.next_fill() else {
            return;
        };
        if next != i || fill.id() != id {
            return;
        }
        // It was laid out, and then so were the others: they are in one list.
        let laid_out = fill.waits();
        let mut room = Room::per_update();
        let mut seen = 0;
        for i in i..self.fields.len() {
            let field = &mut self.fields[i];
            let Some(fill) = &field.fill else { continue };
            if fill.waits() && !laid_out {
                break;
            }
            seen += in_view(fill.rest());
            if next != i && (seen > AT_ONCE || room.is_used()) {
                break;
            }
            field.go_on(&mut room);
            if field.fill.is_none() {
                self.work_out(i);
            }
        }
        self.finish_loading();
    }

    /// After a change of field `i`.
    fn work_out(&mut self, i: usize) {
        let field = &mut self.fields[i];
        if field.fill.is_none() && self.specs[i].writable() {
            field.show();
            field.changed = field.is_changed();
        }
    }

    /// After the user changed field `i`.
    fn field_changed(&mut self, i: usize) {
        self.work_out(i);
        self.make_preview();
    }

    /// Text is still going into a field.
    fn is_filling(&self) -> bool {
        self.next_fill().is_some()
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
        self.adding() && self.fields.get(i).is_some_and(|f| f.null || f.chars > 0)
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

    /// The edit to save, or `None` when there is nothing to save. Goes through all of
    /// the values.
    pub fn edit(&self) -> Option<RowEdit> {
        self.build(Field::value)
    }

    /// The edit with these values, of the fields that [`RowEditor::changed`] tells.
    fn build(&self, value: impl Fn(&Field) -> EditValue) -> Option<RowEdit> {
        if matches!(self.status, Status::Loading) || self.is_filling() {
            return None;
        }
        let updates = matches!(self.mode, Mode::Edit(_));
        let fields: Vec<_> = self
            .specs
            .iter()
            .zip(&self.fields)
            .filter(|(_, f)| f.changed || !updates)
            .map(|(spec, field)| {
                let value = value(field);
                // Whether it changed is known: this is only another one.
                let original = match value {
                    EditValue::Null => EditValue::Text(String::new()),
                    EditValue::Text(_) => EditValue::Null,
                };
                (spec, FieldInput { value, original })
            })
            .collect();
        build_edit(&self.database, &self.table, &self.mode, &fields)
    }

    /// The SQL of what Save writes, with long values cut short. `None` when there is
    /// nothing to save, or not yet.
    pub fn preview(&self) -> Option<&str> {
        self.preview.as_deref()
    }

    fn make_preview(&mut self) {
        // This edit has cut values: it must not leave this function.
        let shown = self.build(Field::shown_value);
        self.preview = shown.map(|edit| self.dialect.preview_sql(&edit));
    }

    /// Whether Save writes this field of an existing row.
    pub fn changed(&self, i: usize) -> bool {
        matches!(self.mode, Mode::Edit(_))
            && self.editable(i)
            && self.fields.get(i).is_some_and(|f| f.changed)
    }

    pub fn update(&mut self, message: RowEditorMessage) -> RowEditorAction {
        match message {
            // What is in a field while it loads stays. Only its editor may scroll.
            RowEditorMessage::Line(i, _)
            | RowEditorMessage::Null(i, _)
            | RowEditorMessage::Bool(i, _)
            | RowEditorMessage::UseDefault(i)
                if self.is_field_filling(i) => {}
            RowEditorMessage::Editor(i, ref action)
                if self.is_field_filling(i) && !matches!(action, Action::Scroll { .. }) => {}
            RowEditorMessage::GoOnFilling(i, id) => self.go_on_filling(i, &id),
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
                    f.set_line(v);
                    self.field_changed(i);
                }
            }
            RowEditorMessage::Bool(i, on) => {
                if let (Some(spec), Some(f)) = (self.specs.get(i), self.fields.get_mut(i)) {
                    f.set_line(spec.bool_text(on).into());
                    self.field_changed(i);
                }
            }
            RowEditorMessage::UseDefault(i) => {
                if let Some(f) = self.fields.get_mut(i) {
                    f.set_line(String::new());
                    self.field_changed(i);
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
                        f.set_line(text);
                        self.field_changed(field);
                        self.confirming = false;
                    }
                    if out.close {
                        self.picker = None;
                    }
                }
            }
            RowEditorMessage::Editor(i, action) => {
                if let Some(f) = self.fields.get_mut(i)
                    && let Some(action) = f.allowed(action)
                    && let Some(e) = &mut f.editor
                {
                    if action.is_edit() {
                        let old = f.edit(action);
                        self.old.extend(old);
                        self.field_changed(i);
                    } else {
                        e.perform(action);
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
                        f.show();
                    }
                    // The text is the same: no need to go through it.
                    f.changed = f.is_changed();
                    self.make_preview();
                }
            }
            RowEditorMessage::Save => {
                if !matches!(self.status, Status::Ready | Status::Failed(_))
                    || self.preview.is_none()
                {
                    return RowEditorAction::None;
                }
                if self.cautious && !self.confirming {
                    self.confirming = true;
                    return RowEditorAction::None;
                }
                if let Some(edit) = self.edit() {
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

    fn is_field_filling(&self, i: usize) -> bool {
        self.fields.get(i).is_some_and(|f| f.fill.is_some())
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
        let busy = matches!(self.status, Status::Loading | Status::Saving) || self.is_filling();

        // In a small window the buttons have to stay in view.
        let fit = FIELDS_FIT.min(window - AROUND_FIELDS);
        let filling = self.next_fill().map(|(i, _)| i);
        let body: Element<'_, RowEditorMessage> = match &self.status {
            // The fields are there while large values go in: that needs a frame.
            Status::Loading if !self.fetched => {
                row![anim::spinner(16.0, motion), text("Loading row…")]
                    .spacing(8)
                    .align_y(Alignment::Center)
                    .into()
            }
            Status::LoadFailed(_) => space().height(0).into(),
            // When the fields don't fit, the list takes the room the title,
            // preview and buttons leave; otherwise it is as tall as it is.
            _ => scrollable(
                column((0..self.specs.len()).map(|i| self.field_view(i, filling == Some(i))))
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
            Status::Loading if self.fetched => {
                row![anim::spinner(14.0, motion), text("Loading row…")]
                    .spacing(8)
                    .align_y(Alignment::Center)
                    .into()
            }
            _ => space().height(0).into(),
        };

        let sql = match self.status {
            Status::Ready | Status::Failed(_) => self.preview(),
            _ => None,
        };
        let preview: Element<'_, RowEditorMessage> = match sql {
            Some(sql) => container(scrollable(
                text(sql)
                    .font(style::MONO)
                    .size(style::size::SMALL)
                    .style(style::weak_text),
            ))
            .width(Fill)
            .max_height(PREVIEW_MAX_HEIGHT)
            .into(),
            None if matches!(self.mode, Mode::Edit(_))
                && matches!(self.status, Status::Ready | Status::Failed(_))
                && !self.is_filling() =>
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
                        .on_press_maybe(sql.is_some().then_some(RowEditorMessage::Save)),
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
                button(save_label).on_press_maybe(sql.is_some().then_some(RowEditorMessage::Save)),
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

    /// `fills`: text goes into this field now.
    fn field_view(&self, i: usize, fills: bool) -> Element<'_, RowEditorMessage> {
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

        // First of all: an editor that is not on screen never fills.
        let input: Element<'_, RowEditorMessage> = if let Some(e) = &f.editor {
            let one_line = f.one_line;
            let editor = text_editor(e)
                .placeholder(placeholder)
                .on_action(move |a| RowEditorMessage::Editor(i, a))
                .key_binding(move |press| match Binding::from_key_press(press) {
                    Some(Binding::Enter) if one_line => {
                        Some(Binding::Custom(RowEditorMessage::Save))
                    }
                    binding => binding,
                })
                .height(Length::Fixed(110.0))
                .font(style::MONO);
            filling(editor, f.fill.as_ref().filter(|_| fills), move |id| {
                RowEditorMessage::GoOnFilling(i, id)
            })
        } else if spec.binary {
            let shown = match f.original {
                Some(_) => f.shown.clone(),
                None if insert => String::new(),
                None => "NULL".into(),
            };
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

    /// An edit dialog for `id` and a long text `body`, which holds this value.
    fn body_editor(dialect: Dialect, body: &str) -> RowEditor {
        let mut e = RowEditor::with_specs(
            1,
            "d".into(),
            "t".into(),
            dialect,
            vec![
                spec("id", false),
                FieldSpec {
                    long_text: true,
                    ..spec("body", true)
                },
            ],
            Mode::Edit(key()),
        );
        e.loaded(
            Ok(vec![Cell::Text("7".into()), Cell::Text(body.into())]),
            Instant::now(),
        );
        e
    }

    fn act(e: &mut RowEditor, action: Action) {
        e.update(RowEditorMessage::Editor(1, action));
    }

    fn insert(c: char) -> Action {
        Action::Edit(Edit::Insert(c))
    }

    fn paste(text: &str) -> Action {
        Action::Edit(Edit::Paste(Arc::new(text.into())))
    }

    #[test]
    fn a_long_value_is_cut_in_the_preview_only() {
        let long = "é".repeat(201);
        let shown = format!("{}… (201 characters)", "é".repeat(200));

        let mut e = editor(Mode::Edit(key()));
        e.update(RowEditorMessage::Line(1, long.clone()));
        let sql = format!("UPDATE `d`.`t` SET `name` = '{shown}' WHERE `id` = '7' LIMIT 1");
        assert_eq!(e.preview(), Some(sql.as_str()));
        assert_eq!(set(&e), [("name".into(), EditValue::Text(long.clone()))]);

        let mut e = editor(Mode::Insert { from: None });
        e.update(RowEditorMessage::Line(1, long.clone()));
        let sql = format!("INSERT INTO `d`.`t` (`name`) VALUES ('{shown}')");
        assert_eq!(e.preview(), Some(sql.as_str()));
        let RowEditorAction::Save(RowEdit::Insert { values, .. }) =
            e.update(RowEditorMessage::Save)
        else {
            panic!("expected an insert")
        };
        assert_eq!(values, [("name".into(), EditValue::Text(long.clone()))]);

        // The same in a multi-line field.
        let mut e = body_editor(Dialect::Postgres, "");
        act(&mut e, paste(&long));
        let sql = format!(r#"UPDATE "d"."t" SET "body" = '{shown}' WHERE "id" = '7'"#);
        assert_eq!(e.preview(), Some(sql.as_str()));
        assert_eq!(set(&e), [("body".into(), EditValue::Text(long))]);

        let mut e = body_editor(Dialect::Postgres, "");
        act(&mut e, paste(&"ab\n".repeat(1_234_567 / 3)));
        fill_up(&mut e);
        let sql = e.preview().expect("a change");
        assert!(sql.contains("ab\nab… (1,234,566 characters)'"), "{sql}");
    }

    #[test]
    fn a_value_of_200_characters_is_not_cut() {
        for value in ["é".repeat(200), "a\n'".repeat(66) + "\r\n"] {
            assert_eq!(value.chars().count(), 200);
            let mut line = editor(Mode::Edit(key()));
            line.update(RowEditorMessage::Line(1, value.clone()));
            let mut long = body_editor(Dialect::MySql, "");
            act(&mut long, paste(&value));
            for e in [line, long] {
                assert!(matches!(&set(&e)[..], [(_, EditValue::Text(v))] if *v == value));
                let whole = Dialect::MySql.preview_sql(&e.edit().unwrap());
                assert_eq!(e.preview(), Some(whole.as_str()));
            }
        }
    }

    #[test]
    fn a_long_key_is_never_cut() {
        let long = "k".repeat(300);
        for (dialect, end) in [
            (Dialect::MySql, format!(" WHERE `id` = '{long}' LIMIT 1")),
            (Dialect::Postgres, format!(r#" WHERE "id" = '{long}'"#)),
        ] {
            let mut e = body_editor(dialect, "");
            e.mode = Mode::Edit(RowKey(vec![("id".into(), long.clone())]));
            act(&mut e, paste(&"v".repeat(300)));
            let sql = e.preview().expect("a change");
            assert!(sql.ends_with(&end), "{sql}");
            assert!(sql.contains("v… (300 characters)'"), "{sql}");
        }
    }

    #[test]
    fn untouched_line_ends_are_no_change() {
        for value in ["a\r\nb", "a\rb", "a\n", "a\n\rb", "", "\n"] {
            let mut e = body_editor(Dialect::MySql, value);
            assert_eq!(e.edit(), None, "{value:?}");
            assert!(!e.changed(1), "{value:?}");
            // Nor when it is typed and taken back.
            act(&mut e, insert('x'));
            let changed = EditValue::Text(format!("x{value}"));
            assert_eq!(set(&e), [("body".into(), changed)]);
            act(&mut e, Action::Edit(Edit::Backspace));
            assert_eq!(e.edit(), None, "{value:?}");
            assert!(!e.changed(1), "{value:?}");
            // In a column that has a single line otherwise.
            let cells = ["7", value].map(|v| Cell::Text(v.into()));
            let mut e = RowEditor::new(
                1,
                "d".into(),
                "t".into(),
                Dialect::MySql,
                &[column("int", None), column("varchar(9)", None)],
                Mode::Edit(key()),
            );
            e.loaded(Ok(cells.into()), Instant::now());
            assert_eq!(e.edit(), None, "{value:?}");
        }
    }

    const LINE: &str = "é, some text of a line\r\n";

    /// Has the text go in, one `update` after the other. Gives how much each took,
    /// over all fields.
    fn fill_up(e: &mut RowEditor) -> Vec<(usize, usize)> {
        let there = |e: &RowEditor| {
            let done = e
                .fields
                .iter()
                .filter_map(|f| Some(f.editor.as_ref()?.text()));
            done.fold((0, 0), |(bytes, lines), text| {
                (bytes + text.len(), lines + text.lines().count())
            })
        };
        let mut sizes = vec![there(e)];
        let mut before = sizes[0];
        while let Some((i, id)) = e.next_fill().map(|(i, fill)| (i, fill.id().clone())) {
            e.update(RowEditorMessage::GoOnFilling(i, id));
            let now = there(e);
            sizes.push((now.0 - before.0, now.1 - before.1));
            before = now;
        }
        sizes
    }

    /// A dialog to duplicate a row with these long texts.
    fn texts_editor(texts: &[String]) -> RowEditor {
        let long = |i| FieldSpec {
            long_text: true,
            ..spec(&format!("c{i}"), true)
        };
        let mut e = RowEditor::with_specs(
            1,
            "d".into(),
            "t".into(),
            Dialect::MySql,
            (0..texts.len()).map(long).collect(),
            Mode::Insert { from: Some(key()) },
        );
        let cells = texts.iter().map(|t| Cell::Text(t.clone())).collect();
        e.loaded(Ok(cells), Instant::now());
        e
    }

    #[test]
    fn saving_waits_until_a_value_is_complete() {
        let large = LINE.repeat(30_000);
        let mut e = texts_editor(&[large.clone(), "small".into()]);
        for _ in 0..2 {
            assert!(matches!(e.status, Status::Loading));
            assert!(matches!(
                e.update(RowEditorMessage::Save),
                RowEditorAction::None
            ));
            assert_eq!((e.edit(), e.preview()), (None, None));
            let (i, id) = e.next_fill().map(|(i, f)| (i, f.id().clone())).unwrap();
            e.update(RowEditorMessage::GoOnFilling(i, id));
        }
        fill_up(&mut e);
        assert!(matches!(e.status, Status::Ready));
        assert!(e.preview().is_some());
        let RowEditorAction::Save(RowEdit::Insert { values, .. }) =
            e.update(RowEditorMessage::Save)
        else {
            panic!("expected an insert")
        };
        let text = |s: &str| EditValue::Text(s.into());
        assert!(values == [("c0".into(), text(&large)), ("c1".into(), text("small"))]);

        // The same while a paste goes in.
        let mut e = body_editor(Dialect::MySql, "old");
        act(&mut e, paste(&large));
        assert!(e.is_filling());
        assert!(matches!(
            e.update(RowEditorMessage::Save),
            RowEditorAction::None
        ));
        assert_eq!((e.edit(), e.preview()), (None, None));
        fill_up(&mut e);
        assert!(set(&e) == [("body".into(), EditValue::Text(large + "old"))]);
    }

    #[test]
    fn a_field_that_loads_can_not_be_changed() {
        let large = LINE.repeat(30_000);
        let mut e = body_editor(Dialect::MySql, &large);
        while e.is_filling() {
            act(&mut e, insert('x'));
            act(&mut e, paste("y"));
            act(&mut e, Action::SelectAll);
            act(&mut e, Action::Scroll { lines: 3 });
            e.update(RowEditorMessage::Null(1, true));
            let (i, id) = e.next_fill().map(|(i, f)| (i, f.id().clone())).unwrap();
            e.update(RowEditorMessage::GoOnFilling(i, id));
        }
        assert_eq!(e.edit(), None);
        assert!(e.fields[1].text() == large && !e.fields[1].null);
        // A field that is complete can.
        let mut e = body_editor(Dialect::MySql, &large);
        e.update(RowEditorMessage::Line(0, "8".into()));
        fill_up(&mut e);
        assert_eq!(set(&e), [("id".into(), EditValue::Text("8".into()))]);
    }

    #[test]
    fn one_update_takes_only_so_much_over_all_fields() {
        for (line, lines) in [(LINE, 9_000), ("a\n", 6_000)] {
            let texts = vec![line.repeat(lines); 4];
            let mut e = texts_editor(&texts);
            let sizes = fill_up(&mut e);
            let (first, rest) = sizes.split_first().unwrap();
            assert!(first.0 <= AT_ONCE && first.1 <= 129, "{first:?}");
            let most = |f: fn(&(usize, usize)) -> usize| rest.iter().map(f).max().unwrap();
            assert!(most(|s| s.0) <= PER_UPDATE, "{sizes:?}");
            // A piece has at most 64 lines, and only the last goes over the limit.
            assert!(most(|s| s.1) <= fill::LINES_PER_UPDATE + 64, "{sizes:?}");
            assert!(e.fields.iter().all(|f| f.text() == texts[0]));
        }
    }

    /// Together they take as long in the first frame as a large one.
    #[test]
    fn many_small_values_share_the_first_frame() {
        let texts: Vec<_> = (0..200)
            .map(|i| format!("{i} {}", "x".repeat(200)))
            .collect();
        let mut e = texts_editor(&texts);
        let sizes = fill_up(&mut e);
        assert!(sizes.iter().all(|s| s.0 <= AT_ONCE), "{sizes:?}");
        assert!(sizes.len() < 20, "{sizes:?}");
        assert!(e.fields.iter().zip(&texts).all(|(f, t)| f.text() == *t));
    }

    #[test]
    fn a_long_value_of_one_line_gets_the_large_editor() {
        for (len, large) in [(ONE_LINE, false), (ONE_LINE + 1, true)] {
            let mut e = postgres_editor(column("character varying", None), Mode::Edit(key()));
            e.loaded(Ok(vec![Cell::Text("x".repeat(len))]), Instant::now());
            fill_up(&mut e);
            assert_eq!(e.fields[0].editor.is_some(), large);
            assert_eq!(e.edit(), None);
        }
    }

    #[test]
    fn a_large_value_is_changed_after_any_edit() {
        let large = LINE.repeat(PER_UPDATE / LINE.len() + 1);
        let mut e = body_editor(Dialect::MySql, &large);
        fill_up(&mut e);
        act(&mut e, Action::Move(text_editor::Motion::DocumentEnd));
        assert!(!e.changed(1));
        e.update(RowEditorMessage::Null(1, true));
        assert!(e.changed(1));
        e.update(RowEditorMessage::Null(1, false));
        assert!(!e.changed(1) && e.edit().is_none() && e.preview().is_none());
        act(&mut e, insert('x'));
        act(&mut e, Action::Edit(Edit::Backspace));
        // What the preview shows is what Save writes.
        assert!(e.changed(1) && e.preview().is_some());
        assert!(set(&e) == [("body".into(), EditValue::Text(large))]);
    }

    #[test]
    fn a_cautious_connection_still_asks() {
        let large = LINE.repeat(30_000);
        let mut e = body_editor(Dialect::MySql, &large).with_caution(true);
        e.update(RowEditorMessage::Save);
        assert!(!e.confirming, "it still loads");
        fill_up(&mut e);
        e.update(RowEditorMessage::Save);
        assert!(!e.confirming, "nothing to save");
        act(&mut e, insert('x'));
        assert!(matches!(
            e.update(RowEditorMessage::Save),
            RowEditorAction::None
        ));
        assert!(e.confirming);
        let RowEditorAction::Save(RowEdit::Update { set, .. }) = e.update(RowEditorMessage::Save)
        else {
            panic!("expected an update")
        };
        assert!(set == [("body".into(), EditValue::Text(format!("x{large}")))]);
    }

    /// The count and the start follow each edit without going through all of the text.
    #[test]
    fn the_preview_follows_every_edit() {
        use text_editor::Motion;
        let many = "l\n".repeat(800);
        let actions = [
            insert('é'),
            Action::Edit(Edit::Enter),
            Action::Edit(Edit::Backspace),
            Action::Edit(Edit::Delete),
            Action::Edit(Edit::Indent),
            Action::Edit(Edit::Unindent),
            paste("p\r\nqé\n"),
            paste(&many),
            paste(""),
            Action::Move(Motion::Up),
            Action::Move(Motion::Right),
            Action::Move(Motion::DocumentStart),
            Action::Move(Motion::DocumentEnd),
            Action::Select(Motion::Left),
            Action::Select(Motion::Down),
            Action::Select(Motion::DocumentStart),
            Action::Select(Motion::DocumentEnd),
            Action::SelectWord,
            Action::SelectLine,
            Action::SelectAll,
        ];
        let mut random = 7_u32;
        let mut anew = 0;
        for text in ["", "ab", "a\r\nb\rc\n\nd e\n", &LINE.repeat(300)] {
            let mut e = body_editor(Dialect::MySql, text);
            fill_up(&mut e);
            for _ in 0..400 {
                random = random.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                let action = actions[(random >> 16) as usize % actions.len()].clone();
                let what = format!("{action:?}");
                act(&mut e, action);
                anew += e.old.drain(..).count();
                fill_up(&mut e);
                let now = e.fields[1].text();
                assert_eq!(e.fields[1].chars, now.chars().count(), "{what}");
                assert_eq!(e.changed(1), now != text, "{what}");
                let mut whole = Field::blank(false);
                whole.set_line(now);
                whole.show();
                assert_eq!(e.fields[1].shown, whole.shown, "{what}");
            }
        }
        assert!(anew > 0, "no edit started from an empty editor");
    }

    #[test]
    fn replacing_a_large_value_is_quick() {
        let large = "a\n".repeat(100_000);
        let mut e = body_editor(Dialect::MySql, &large);
        fill_up(&mut e);
        act(&mut e, Action::SelectAll);
        act(&mut e, paste("new"));
        assert_eq!(e.old.len(), 1, "it moved every line");
        assert_eq!(set(&e), [("body".into(), EditValue::Text("new".into()))]);
        // A part of it too, and what is around that stays.
        let mut e = body_editor(Dialect::MySql, &large);
        fill_up(&mut e);
        act(&mut e, insert('x'));
        act(&mut e, Action::Select(text_editor::Motion::DocumentEnd));
        act(&mut e, Action::Edit(Edit::Backspace));
        fill_up(&mut e);
        assert_eq!(e.old.len(), 1, "it moved every line");
        assert_eq!(set(&e), [("body".into(), EditValue::Text("x".into()))]);
    }

    #[test]
    fn the_row_is_filled_in_once() {
        let mut e = editor(Mode::Edit(key()));
        e.update(RowEditorMessage::Line(1, "Grace".into()));
        e.loaded(Err("The connection was lost".into()), Instant::now());
        let again = ["7", "Ada", "x"].map(|v| Cell::Text(v.into()));
        e.loaded(Ok(again.into()), Instant::now());
        assert!(matches!(e.status, Status::Ready));
        assert_eq!(set(&e), [("name".into(), EditValue::Text("Grace".into()))]);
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
