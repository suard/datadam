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
    /// Until the text changes.
    measured: Cell<Option<Measured>>,
    /// The paste that the worker reads. Until it is there, nothing can be edited
    /// and the field is not asked for its rows.
    reading: Option<Reading>,
}

struct Reading {
    number: u64,
    /// The user asked for the rows already: they are loaded when it is there.
    load: bool,
}

/// The text of a field, measured.
#[derive(Clone, Copy)]
struct Measured {
    /// Where the caret was then, in bytes, and how wide the text before it is.
    /// Not an `f32`: over many steps the rounding would add up.
    caret: usize,
    before: f64,
    all: f64,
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
            measured: Cell::default(),
            reading: None,
        };
        new.complete(fill);
        new
    }

    /// For after every change of the text. Puts the rest of a long text in at once:
    /// iced lays out a line as a whole, so in pieces it would only take longer.
    fn complete(&mut self, fill: Option<Fill>) {
        self.measured.take();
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
        let width = |s: &str| f64::from(text_width(s, style::size::BODY, style::MONO));
        let (text, caret) = (self.text(), self.caret());
        let measured = match self.measured.get() {
            Some(old) => {
                // From the nearest place that is known.
                let known = [(0, 0.0), (old.caret, old.before), (text.len(), old.all)];
                let nearest = known.into_iter().min_by_key(|(at, _)| at.abs_diff(caret));
                let (at, before) = nearest.unwrap_or_default();
                let before = if at <= caret {
                    before + width(&text[at..caret])
                } else {
                    before - width(&text[caret..at])
                };
                Measured {
                    caret,
                    before,
                    ..old
                }
            }
            None => {
                let before = width(&text[..caret]);
                let all = before + width(&text[caret..]);
                Measured { caret, before, all }
            }
        };
        self.measured.set(Some(measured));
        (measured.before as f32, measured.all as f32)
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
            ClauseEdit::Do(action) => {
                let changes = action.is_edit();
                let fill = self.history.perform(&mut self.content, action);
                if !changes {
                    return Edited::Done;
                }
                fill
            }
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
            // The end of the text is known, so a move to it is not measured.
            let changes = !matches!(change, ClauseEdit::Do(Action::Move(_)));
            field.edit(Dialect::MySql, change);
            let wide = text_width(text, style::size::BODY, style::MONO);
            assert_eq!(measured(&field), (changes, (wide, wide)), "{text}");
            assert!(!measured(&field).0);
        }
        field.set("id = 11111");
        assert!(measured(&field).0);
    }

    /// Every arrow key moves the caret, and nothing else.
    #[test]
    fn a_step_of_the_caret_measures_only_that_step() {
        let long = "id = 1 OR ".repeat(1000);
        let mut field = ClauseText::new(&long);
        let measured = |field: &ClauseText| {
            let before = LOOKED_UP.get();
            let widths = field.widths();
            (LOOKED_UP.get() - before, widths)
        };
        let wide = |s: &str| text_width(s, style::size::BODY, style::MONO);
        let (all, (start, total)) = measured(&field);
        assert_eq!((all, start), (long.len(), 0.0));
        let near = |a: f32, b: f32| (a - b).abs() < 0.1;
        assert!(near(total, wide(&long)));

        let len = long.len();
        for (action, caret, most) in [
            (Action::Move(Motion::Right), 1, 1),
            (Action::Select(Motion::Right), 2, 1),
            (Action::Move(Motion::Left), 1, 1),
            (Action::Move(Motion::WordRight), 2, 1),
            (Action::Move(Motion::End), len, 0),
            (Action::Move(Motion::Left), len - 1, 1),
            (Action::SelectAll, len, 1),
            (Action::Scroll { lines: 1 }, len, 0),
            (Action::Move(Motion::Home), 0, 0),
        ] {
            let what = format!("{action:?}");
            field.edit(Dialect::MySql, ClauseEdit::Do(action));
            assert_eq!(field.caret(), caret, "{what}");
            let (looked_up, widths) = measured(&field);
            assert!(looked_up <= most, "{what}: {looked_up}");
            assert!(near(widths.0, wide(&long[..caret])), "{what}: {widths:?}");
            assert_eq!(widths.1, total, "{what}");
        }
    }

    /// Rounding does not add up over many steps.
    #[test]
    fn the_caret_is_in_its_place_after_many_steps() {
        let long = "id = 1 OR ".repeat(10_000);
        let mut field = ClauseText::new(&long);
        field.widths();
        field.edit(Dialect::MySql, ClauseEdit::Do(Action::Move(Motion::End)));
        for _ in 0..1000 {
            let left = ClauseEdit::Do(Action::Move(Motion::Left));
            field.edit(Dialect::MySql, left);
            field.widths();
        }
        let before = &long[..long.len() - 1000];
        let before = text_width(before, style::size::BODY, style::MONO);
        assert!((field.widths().0 - before).abs() < 0.5);
    }
}
