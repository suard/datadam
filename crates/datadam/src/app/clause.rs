//! The text of a `WHERE` or `ORDER BY` field: one line in a text editor, for
//! the colours, with undo and redo.

use std::cell::Cell;
use std::ops::Range;
use std::sync::Arc;

use iced::widget::text_editor::{Action, Content, Edit};

use super::edit_history::{EditHistory, offset_of};
use crate::ui::fill::{Fill, filled};
use crate::ui::highlight::{COLOURED, Colours};
use crate::ui::style;
use crate::ui::text_width::text_width;
use datadam_core::domain::{Dialect, sql};

pub use datadam_core::usecase::complete::TableClause as Clause;

#[derive(Clone, Debug)]
pub enum ClauseEdit {
    Do(Action),
    Undo,
    Redo,
}

pub struct ClauseText {
    content: Content,
    history: EditHistory,
    /// What [`Self::widths`] gives, until something changes.
    widths: Cell<Option<(f32, f32)>>,
    /// The paste that the worker reads. Until it is there, nothing can be edited
    /// and the field is not asked for its rows.
    reading: Option<u64>,
}

/// What came of an edit.
pub(super) enum Edited {
    Done,
    /// A paste that would mean something else on one line: nothing changed.
    Refused,
    /// A paste that takes long to put on one line. [`ClauseText::read`] and
    /// [`ClauseText::paste_line`] go on with it.
    Long {
        before: String,
        text: Arc<String>,
    },
}

impl ClauseText {
    pub fn new(text: &str) -> Self {
        let (content, fill) = filled(text);
        let mut new = Self {
            content,
            history: EditHistory::new(text.into()),
            widths: Cell::default(),
            reading: None,
        };
        new.complete(fill);
        new
    }

    /// For after every change. Puts the rest of a long text in at once: iced lays
    /// out a line as a whole, so in pieces it would only take longer.
    fn complete(&mut self, fill: Option<Fill>) {
        self.widths.take();
        if let Some(mut fill) = fill {
            while !fill.go_on(&mut self.content) {}
        }
    }

    /// What was in the editor before the whole text was put in anew.
    pub(super) fn take_old(&mut self) -> Option<Content> {
        self.history.old.take()
    }

    pub fn content(&self) -> &Content {
        &self.content
    }

    /// The text without its keyword.
    pub fn text(&self) -> &str {
        self.history.text()
    }

    pub fn colours(&self) -> Colours {
        self.history.colours()
    }

    /// Where the caret is in [`Self::text`], in bytes.
    pub(super) fn caret(&self) -> usize {
        let caret = self.content.cursor().position;
        offset_of(&self.content, caret, self.text().len())
    }

    /// Where the caret is in the text, and how wide the text is, in the size and
    /// font of the field.
    pub fn widths(&self) -> (f32, f32) {
        if let Some(widths) = self.widths.get() {
            return widths;
        }
        let width = |s: &str| text_width(s, style::size::BODY, style::MONO);
        let (before, after) = self.text().split_at(self.caret());
        let caret = width(before);
        let widths = (caret, caret + width(after));
        self.widths.set(Some(widths));
        widths
    }

    /// Puts a suggestion in the place of the word it is for.
    pub(super) fn insert(&mut self, word: Range<usize>, with: &str, caret: usize) {
        self.reading = None;
        let fill = self.history.insert(&mut self.content, word, with, caret);
        self.complete(fill);
    }

    /// Puts another text in its place, as one step that can be undone.
    pub(super) fn set(&mut self, text: &str) {
        self.reading = None;
        if self.text() != text {
            let all = 0..self.text().len();
            self.insert(all, text, text.len());
        }
    }

    pub(super) fn is_reading(&self) -> bool {
        self.reading.is_some()
    }

    /// The worker reads a paste, with this number.
    pub(super) fn read(&mut self, number: u64) {
        self.reading = Some(number);
    }

    /// The worker has read the paste with this number: `None` when it would mean
    /// something else on one line. `false` when another text came first.
    pub(super) fn paste_line(&mut self, number: u64, line: Option<String>) -> bool {
        if self.reading != Some(number) {
            return false;
        }
        self.reading = None;
        self.paste(line.unwrap_or_default());
        true
    }

    fn paste(&mut self, line: String) {
        if !line.is_empty() {
            let paste = Action::Edit(Edit::Paste(Arc::new(line)));
            let fill = self.history.perform(&mut self.content, paste);
            self.complete(fill);
        }
    }

    pub(super) fn edit(&mut self, dialect: Dialect, edit: ClauseEdit) -> Edited {
        let fill = match edit {
            ClauseEdit::Undo => self.history.undo(&mut self.content),
            ClauseEdit::Redo => self.history.redo(&mut self.content),
            ClauseEdit::Do(Action::Edit(Edit::Enter | Edit::Insert('\n' | '\r'))) => None,
            ClauseEdit::Do(Action::Edit(Edit::Paste(text))) => {
                let before = self.before_paste();
                if before.len() + text.len() > COLOURED && text.contains(['\r', '\n']) {
                    let before = before.to_string();
                    return Edited::Long { before, text };
                }
                let Some(line) = sql::on_one_line(dialect, before, &text) else {
                    return Edited::Refused;
                };
                self.paste(line);
                None
            }
            ClauseEdit::Do(action) => self.history.perform(&mut self.content, action),
        };
        self.complete(fill);
        Edited::Done
    }

    /// What stays in front of a pasted text.
    fn before_paste(&self) -> &str {
        let selection = self.content.cursor().selection;
        let len = self.text().len();
        let caret = self.caret();
        let start = selection.map_or(caret, |s| offset_of(&self.content, s, len).min(caret));
        &self.text()[..start]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::text_width::LOOKED_UP;
    use iced::widget::text_editor::Motion;

    /// The field asks for it at every layout, and a filter can be long.
    #[test]
    fn the_text_is_measured_only_after_a_change() {
        let mut field = ClauseText::new("id = 1");
        let measured = |field: &ClauseText| {
            let before = LOOKED_UP.get();
            let widths = field.widths();
            (LOOKED_UP.get() - before > 0, widths)
        };
        let (first, (caret, all)) = measured(&field);
        assert!(first && caret == 0.0);
        assert_eq!(measured(&field), (false, (caret, all)));

        let changes = [
            ClauseEdit::Do(Action::Move(Motion::End)),
            ClauseEdit::Do(Action::Edit(Edit::Insert('2'))),
            ClauseEdit::Undo,
            ClauseEdit::Redo,
        ];
        let texts = ["id = 1", "id = 12", "id = 1", "id = 12"];
        for (change, text) in changes.into_iter().zip(texts) {
            field.edit(Dialect::MySql, change);
            let wide = text_width(text, style::size::BODY, style::MONO);
            assert_eq!(measured(&field), (true, (wide, wide)), "{text}");
            assert!(!measured(&field).0);
        }
        field.set("id = 11111");
        assert!(measured(&field).0);
    }
}
