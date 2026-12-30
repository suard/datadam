//! The text of a `WHERE` or `ORDER BY` field: one line in a text editor, for
//! the colours, with undo and redo.

use std::ops::Range;
use std::sync::Arc;

use iced::advanced::text::editor::Position;
use iced::widget::text_editor::{Action, Content, Edit};

use super::edit_history::EditHistory;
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
        let content = Content::with_text(text);
        let history = EditHistory::new(&content);
        Self { content, history }
    }

    pub fn content(&self) -> &Content {
        &self.content
    }

    /// The text without its keyword. It has a line break only when the app put
    /// it there, as a part of a value.
    pub fn text(&self) -> String {
        self.content.text()
    }

    /// Where the caret is in [`Self::text`], in bytes.
    pub(super) fn caret(&self) -> usize {
        super::query::cursor_offset(&self.content)
    }

    /// Puts a suggestion in the place of the word it is for.
    pub(super) fn insert(&mut self, word: Range<usize>, with: &str, caret: usize) {
        self.history.insert(&mut self.content, word, with, caret);
    }

    /// Puts another text in its place, as one step that can be undone.
    pub(super) fn set(&mut self, text: &str) {
        let old = self.text();
        if old != text {
            let all = 0..old.len();
            self.history
                .insert(&mut self.content, all, text, text.len());
        }
    }

    /// `false` when it is a paste that would mean something else on one line:
    /// then nothing changes.
    pub(super) fn edit(&mut self, dialect: Dialect, edit: ClauseEdit) -> bool {
        let action = match edit {
            ClauseEdit::Undo => {
                self.history.undo(&mut self.content);
                return true;
            }
            ClauseEdit::Redo => {
                self.history.redo(&mut self.content);
                return true;
            }
            ClauseEdit::Do(Action::Edit(Edit::Enter | Edit::Insert('\n' | '\r'))) => return true,
            ClauseEdit::Do(Action::Edit(Edit::Paste(text))) => {
                let Some(line) = sql::on_one_line(dialect, &self.before_paste(), &text) else {
                    return false;
                };
                if line.is_empty() {
                    return true;
                }
                Action::Edit(Edit::Paste(Arc::new(line)))
            }
            ClauseEdit::Do(action) => action,
        };
        self.history.perform(&mut self.content, action);
        true
    }

    /// What stays in front of a pasted text.
    fn before_paste(&self) -> String {
        let cursor = self.content.cursor();
        let at = |p: Position| super::edit_history::offset_of(&self.content, p);
        let caret = at(cursor.position);
        let start = cursor.selection.map_or(caret, |s| at(s).min(caret));
        self.text()[..start].to_string()
    }
}
