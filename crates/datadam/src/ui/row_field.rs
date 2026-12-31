//! The value of one column in the row editor. It keeps what the SQL there shows of it,
//! and whether it changed, without going through all of a large value.

use std::cell::Cell;
use std::ops::RangeInclusive;
use std::sync::Arc;

use iced::advanced::text::editor::{LineEnding, Position};
use iced::widget::text_editor::{Action, Content, Edit};

use crate::app::EditHistory;
use crate::ui::fill::{
    self, Fill as Filling, MAX_MOVED, PER_UPDATE, Room, Then, inserts, lines_moved_in,
};
use crate::ui::format::start_of;
use datadam_core::domain::EditValue;
use datadam_core::usecase::rows::FieldSpec;

/// The most characters of a value that the preview shows.
const SHOWN: usize = 200;

/// From more bytes on, a value of one line gets the large editor. The field for one line
/// lays out all of its text after each key and copies it in every frame: at 4 kB
/// that takes 3 ms, at 8 kB 5 to 6.
pub(super) const ONE_LINE: usize = 4 * 1024;

/// The most bytes that are counted when a row arrives, over all fields.
const COUNTED: usize = 4 * 1024 * 1024;

pub(super) struct Field {
    /// Single-line value, or `None` for a field with the multi-line editor.
    pub(super) line: Option<String>,
    /// `None` until the field comes into view: to make and lay out one for each of
    /// 1,000 columns takes long.
    pub(super) editor: Option<Content>,
    /// The value that goes into the editor, which is also what Save writes as long
    /// as nobody edited it.
    pub(super) value: Arc<String>,
    /// The value is large, or came after so many bytes that it was not counted: it goes
    /// in, piece by piece, also out of view.
    pub(super) large: bool,
    /// The editor was laid out.
    pub(super) laid_out: Cell<bool>,
    /// What is not in the editor yet. Until it is, the field keeps its value.
    pub(super) fill: Option<Filling>,
    /// The editor holds a value of one line, only because it is long. No line break
    /// goes in, and Enter saves.
    pub(super) one_line: bool,
    pub(super) null: bool,
    /// The loaded value (edit mode): `None` = NULL. Binary cells show this label.
    pub(super) original: Option<Arc<String>>,
    /// The text in the editor was edited.
    pub(super) edited: bool,
    /// How many characters the text has.
    pub(super) chars: usize,
    /// The text as the preview shows it.
    pub(super) shown: String,
    /// The value is another than the loaded one.
    pub(super) changed: bool,
}

impl Field {
    pub(super) fn blank(long_text: bool) -> Self {
        Self {
            line: (!long_text).then(String::new),
            editor: None,
            value: Arc::default(),
            large: false,
            laid_out: Cell::new(false),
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

    /// Fills a field of a new dialog with the loaded value. `counted` is how many bytes
    /// of the values were counted by now.
    pub(super) fn load(&mut self, spec: &FieldSpec, value: Arc<String>, counted: &mut usize) {
        let breaks = value.contains('\n');
        if !spec.writable() {
            // Only shown, and never with an editor.
            self.line = Some(String::new());
            self.shown = shortened(value.chars().take(SHOWN).collect(), value.chars().count());
        } else if spec.long_text || breaks || value.len() > ONE_LINE {
            self.one_line = !spec.long_text && !value.contains(['\n', '\r']);
            self.line = None;
            self.large = value.len() > PER_UPDATE || *counted + value.len() > COUNTED;
            if !self.large {
                *counted += value.len();
                self.chars = value.chars().count();
            }
            self.value = value;
        } else {
            self.line = Some(value.to_string());
        }
    }

    /// It has the multi-line editor, or gets it once it is in view.
    pub(super) fn has_editor(&self) -> bool {
        self.line.is_none()
    }

    /// Makes the editor. What does not fit in the `room` follows later.
    pub(super) fn make_editor(&mut self, room: &mut Room) {
        let (content, fill) = fill::filled_within(self.value.clone(), room);
        let there = fill.as_ref().map_or(&**self.value, Filling::done);
        self.chars = there.chars().count();
        (self.editor, self.fill, self.large) = (Some(content), fill, false);
        self.laid_out.set(false);
    }

    /// What an action does here. `None`: nothing.
    pub(super) fn allowed(&self, action: Action) -> Option<Action> {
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
    pub(super) fn text(&self) -> String {
        match (&self.line, &self.editor) {
            (Some(s), _) => s.clone(),
            (None, Some(e)) if self.edited => e.text(),
            (None, _) => self.value.to_string(),
        }
    }

    pub(super) fn value(&self) -> EditValue {
        if self.null {
            EditValue::Null
        } else {
            EditValue::Text(self.text())
        }
    }

    pub(super) fn shown_value(&self) -> EditValue {
        if self.null {
            EditValue::Null
        } else {
            EditValue::Text(self.shown.clone())
        }
    }

    pub(super) fn set_line(&mut self, value: String) {
        self.line = Some(value);
        self.null = false;
    }

    /// Performs an edit in the multi-line editor. Gives the editor that another one
    /// replaced, if any: to free it can take long.
    pub(super) fn edit(&mut self, action: Action) -> Option<Content> {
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
            self.laid_out.set(self.laid_out.get() && old.is_none());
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
    pub(super) fn go_on(&mut self, room: &mut Room) {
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
    pub(super) fn show(&mut self) {
        if let Some(line) = &self.line {
            self.chars = line.chars().count();
        }
        let start = match (&self.line, &self.editor) {
            (Some(line), _) => line.chars().take(SHOWN).collect(),
            (None, Some(content)) => first_chars(content, SHOWN),
            (None, None) => self.value.chars().take(SHOWN).collect(),
        };
        self.shown = shortened(start, self.chars);
    }

    pub(super) fn is_changed(&self) -> bool {
        let Some(original) = &self.original else {
            return !self.null;
        };
        if self.null {
            return true;
        }
        match (&self.line, &self.editor) {
            (Some(line), _) => *line != **original,
            (None, _) if !self.edited => false,
            // To compare a large one takes long. Writing the same does no harm.
            (None, Some(_)) if original.len() > PER_UPDATE => true,
            // Only what is as long is worth the copy.
            (None, Some(content)) => {
                self.chars != original.chars().count() || content.text() != **original
            }
            (None, None) => false,
        }
    }
}

/// A value of so many characters, of which this is the start.
fn shortened(start: String, chars: usize) -> String {
    if chars > SHOWN {
        start_of(&start, chars)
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
