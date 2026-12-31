//! The text of a `WHERE` or `ORDER BY` field: one line in a text editor, for
//! the colours, with undo and redo.

use std::ops::Range;
use std::sync::Arc;

use iced::widget::text_editor::{Action, Content, Edit};

use super::edit_history::{EditHistory, offset_of};
use crate::ui::fill::Editor;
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
    /// Never left with a part of the text: iced lays out a line as a whole, so in pieces
    /// a long one would only take longer.
    content: Editor,
    history: EditHistory,
    /// The paste that the worker reads. Until it is there, nothing can be edited
    /// and the field is not asked for its rows.
    reading: Option<Reading>,
}

struct Reading {
    number: u64,
    /// The user asked for the rows already: they are loaded when it is there.
    load: bool,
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
        let mut content = Editor::new(text);
        content.finish();
        Self {
            content,
            history: EditHistory::new(text.into()),
            reading: None,
        }
    }

    /// What was in the editor before the whole text was put in anew.
    pub(super) fn take_old(&mut self) -> Option<Content> {
        self.content.take_old()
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
        let width = |s: &str| text_width(s, style::size::BODY, style::MONO);
        let (before, after) = self.text().split_at(self.caret());
        let before = width(before);
        (before, before + width(after))
    }

    /// Puts a suggestion in the place of the word it is for.
    pub(super) fn insert(&mut self, word: Range<usize>, with: &str, caret: usize) {
        self.reading = None;
        self.history.insert(&mut self.content, word, with, caret);
        self.content.finish();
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
        let load = false;
        self.reading = Some(Reading { number, load });
    }

    /// The rows are to be loaded when the paste is there, if one is being read.
    pub(super) fn load_when_read(&mut self) {
        if let Some(reading) = &mut self.reading {
            reading.load = true;
        }
    }

    /// Not any more. Says whether they were.
    pub(super) fn forget_load(&mut self) -> bool {
        let reading = self.reading.as_mut();
        reading.is_some_and(|r| std::mem::take(&mut r.load))
    }

    /// The worker has read the paste with this number: `None` when it would mean
    /// something else on one line. Says whether to load the rows now; nothing
    /// when another text came first.
    pub(super) fn paste_line(&mut self, number: u64, line: Option<String>) -> Option<bool> {
        let reading = self.reading.take_if(|r| r.number == number)?;
        self.paste(line.unwrap_or_default());
        Some(reading.load)
    }

    fn paste(&mut self, line: String) {
        if !line.is_empty() {
            let paste = Action::Edit(Edit::Paste(Arc::new(line)));
            self.history.perform(&mut self.content, paste);
            self.content.finish();
        }
    }

    pub(super) fn edit(&mut self, dialect: Dialect, edit: ClauseEdit) -> Edited {
        match edit {
            ClauseEdit::Undo => self.history.undo(&mut self.content),
            ClauseEdit::Redo => self.history.redo(&mut self.content),
            ClauseEdit::Do(Action::Edit(Edit::Enter | Edit::Insert('\n' | '\r'))) => {}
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
            }
            ClauseEdit::Do(action) => {
                let changes = action.is_edit();
                self.history.perform(&mut self.content, action);
                if !changes {
                    return Edited::Done;
                }
            }
        }
        self.content.finish();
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
    use iced::widget::text_editor::Motion;

    #[test]
    fn the_widths_are_those_of_the_text_and_of_what_is_before_the_caret() {
        let text = "id = 'é' OR ".repeat(100);
        let mut field = ClauseText::new(&text);
        let wide = |s: &str| text_width(s, style::size::BODY, style::MONO);
        let near = |a: f32, b: f32| (a - b).abs() < 0.1;
        for (action, caret) in [
            (Action::Move(Motion::Right), 1),
            (Action::Select(Motion::Right), 2),
            (Action::Move(Motion::End), text.len()),
            (Action::Move(Motion::Left), text.len() - 1),
            (Action::SelectAll, text.len()),
            (Action::Move(Motion::Home), 0),
        ] {
            let what = format!("{action:?}");
            field.edit(Dialect::MySql, ClauseEdit::Do(action));
            assert_eq!(field.caret(), caret, "{what}");
            let (before, all) = field.widths();
            assert!(near(before, wide(&text[..caret])), "{what}: {before}");
            assert!(near(all, wide(&text)), "{what}: {all}");
        }
        field.set("id = 11");
        assert_eq!(field.widths(), (wide("id = 11"), wide("id = 11")));
    }
}
