//! The text of a `WHERE` or `ORDER BY` field: one line in a text editor, for
//! the colours, with undo and redo.

use std::ops::Range;
use std::sync::Arc;

use iced::widget::text_editor::{Action, Content, Edit};

use super::edit_history::{EditHistory, offset_of};
use crate::ui::fill::{Fill, filled};
use crate::ui::highlight::Colours;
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
}

impl ClauseText {
    pub fn new(text: &str) -> Self {
        let (content, fill) = filled(text);
        let mut new = Self {
            content,
            history: EditHistory::new(text.into()),
        };
        new.complete(fill);
        new
    }

    /// Puts the rest of a long text in at once: iced lays out a line as a whole,
    /// so in pieces it would only take longer.
    fn complete(&mut self, fill: Option<Fill>) {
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

    /// Puts a suggestion in the place of the word it is for.
    pub(super) fn insert(&mut self, word: Range<usize>, with: &str, caret: usize) {
        let fill = self.history.insert(&mut self.content, word, with, caret);
        self.complete(fill);
    }

    /// Puts another text in its place, as one step that can be undone.
    pub(super) fn set(&mut self, text: &str) {
        if self.text() != text {
            let all = 0..self.text().len();
            self.insert(all, text, text.len());
        }
    }

    /// `false` when it is a paste that would mean something else on one line:
    /// then nothing changes.
    pub(super) fn edit(&mut self, dialect: Dialect, edit: ClauseEdit) -> bool {
        let fill = match edit {
            ClauseEdit::Undo => self.history.undo(&mut self.content),
            ClauseEdit::Redo => self.history.redo(&mut self.content),
            ClauseEdit::Do(Action::Edit(Edit::Enter | Edit::Insert('\n' | '\r'))) => None,
            ClauseEdit::Do(Action::Edit(Edit::Paste(text))) => {
                let Some(line) = sql::on_one_line(dialect, self.before_paste(), &text) else {
                    return false;
                };
                if line.is_empty() {
                    return true;
                }
                let paste = Action::Edit(Edit::Paste(Arc::new(line)));
                self.history.perform(&mut self.content, paste)
            }
            ClauseEdit::Do(action) => self.history.perform(&mut self.content, action),
        };
        self.complete(fill);
        true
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
