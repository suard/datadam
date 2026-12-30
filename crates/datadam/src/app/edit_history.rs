//! Undo and redo in the SQL editor: iced's text editor has neither.

use std::collections::VecDeque;
use std::ops::Range;

use iced::advanced::text::editor::{Cursor, LineEnding, Position};
use iced::widget::text_editor::{Action, Content, Edit};

const MAX_STEPS: usize = 200;

/// What was edited in one text editor. Only sees what goes through
/// [`EditHistory::perform`].
pub struct EditHistory {
    /// The text as it is now, to see what the next edit changes.
    text: String,
    done: VecDeque<Step>,
    undone: Vec<Step>,
    /// The next edit may still become a part of the last step.
    open: bool,
}

/// One change: at `at`, `removed` made way for `inserted`.
struct Step {
    at: usize,
    removed: String,
    inserted: String,
    kind: Kind,
    before: Cursor,
    after: Cursor,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Typing,
    Erasing,
    /// Always a step of its own.
    Whole,
}

impl EditHistory {
    pub fn new(content: &Content) -> Self {
        Self {
            text: content.text(),
            done: VecDeque::new(),
            undone: Vec::new(),
            open: false,
        }
    }

    /// Performs an action on the editor, and remembers what it changed.
    pub fn perform(&mut self, content: &mut Content, action: Action) {
        let Action::Edit(edit) = &action else {
            // Going elsewhere ends a step; scrolling does not go anywhere.
            self.open &= matches!(action, Action::Scroll { .. });
            content.perform(action);
            return;
        };
        let kind = kind(edit);
        let before = content.cursor();
        content.perform(action);
        let after = content.cursor();
        let text = content.text();
        let (from, to) = changed(&self.text, &text, offset_of(content, after.position));
        if from.is_empty() && to.is_empty() {
            return;
        }
        let removed = self.text[from.clone()].to_string();
        let step = Step {
            at: from.start,
            // Erasing a selection is one thing, not a series of characters.
            kind: if kind == Kind::Erasing && removed.chars().count() > 1 {
                Kind::Whole
            } else {
                kind
            },
            removed,
            inserted: text[to].to_string(),
            before,
            after,
        };
        self.text = text;
        let step = match self.done.back_mut() {
            Some(last) if self.open => last.join(step),
            _ => Some(step),
        };
        self.undone.clear();
        if let Some(step) = step {
            self.push(step);
        }
        self.open = kind != Kind::Whole;
    }

    fn push(&mut self, step: Step) {
        self.done.push_back(step);
        if self.done.len() > MAX_STEPS {
            self.done.pop_front();
        }
    }

    /// Puts `with` in the place of a part of the text, as one step, and the
    /// caret at `caret` in the new text. Undoing it brings the caret back to
    /// where it is now.
    pub fn insert(&mut self, content: &mut Content, range: Range<usize>, with: &str, caret: usize) {
        let before = content.cursor();
        let removed = self.text[range.clone()].to_string();
        self.replace(content, range.clone(), with);
        content.move_to(Cursor {
            position: position_of(content, caret),
            selection: None,
        });
        self.undone.clear();
        self.push(Step {
            at: range.start,
            removed,
            inserted: with.to_string(),
            kind: Kind::Whole,
            before,
            after: content.cursor(),
        });
    }

    /// Takes the last step back.
    pub fn undo(&mut self, content: &mut Content) {
        if let Some(step) = self.done.pop_back() {
            let range = step.at..step.at + step.inserted.len();
            self.replace(content, range, &step.removed);
            content.move_to(step.before);
            if step.before.selection.is_some() {
                // What was selected, also when that was by word or by line:
                // of those the cursor only knows where they were clicked.
                content.move_to(Cursor {
                    position: position_of(content, step.at + step.removed.len()),
                    selection: Some(position_of(content, step.at)),
                });
            }
            self.undone.push(step);
        }
    }

    /// Does the step again that was last undone.
    pub fn redo(&mut self, content: &mut Content) {
        if let Some(step) = self.undone.pop() {
            let range = step.at..step.at + step.removed.len();
            self.replace(content, range, &step.inserted);
            content.move_to(step.after);
            self.done.push_back(step);
        }
    }

    fn replace(&mut self, content: &mut Content, range: Range<usize>, with: &str) {
        self.open = false;
        let start = position_of(content, range.start);
        let end = position_of(content, range.end);
        self.text.replace_range(range.clone(), with);
        // As an edit, so that the editor keeps its scroll position.
        content.move_to(Cursor {
            position: end,
            selection: (!range.is_empty()).then_some(start),
        });
        content.perform(Action::Edit(if with.is_empty() {
            Edit::Delete
        } else {
            Edit::Paste(std::sync::Arc::new(with.to_string()))
        }));
        if content.text() != self.text {
            // The editor made something else of it, such as of a rare line
            // ending. The right text matters more than the scroll position.
            *content = Content::with_text(&self.text);
        }
    }
}

impl Step {
    /// Makes `next` a part of this step, or gives it back: a word is a step,
    /// with the white space that was typed or erased after it.
    fn join(&mut self, next: Step) -> Option<Step> {
        if self.kind != next.kind {
            return Some(next);
        }
        let blank = |c: Option<char>| c.is_some_and(char::is_whitespace);
        match self.kind {
            Kind::Typing => {
                let word_starts =
                    blank(self.inserted.chars().last()) && !blank(next.inserted.chars().next());
                let goes_on = next.at == self.at + self.inserted.len() && next.removed.is_empty();
                if !goes_on || word_starts {
                    return Some(next);
                }
                self.inserted.push_str(&next.inserted);
            }
            Kind::Erasing => {
                let backwards = next.at + next.removed.len() == self.at;
                if !backwards && next.at != self.at {
                    return Some(next);
                }
                let edge = if backwards {
                    self.removed.chars().next()
                } else {
                    self.removed.chars().last()
                };
                if blank(edge) && !blank(next.removed.chars().next()) {
                    return Some(next);
                }
                if backwards {
                    self.removed.insert_str(0, &next.removed);
                } else {
                    self.removed.push_str(&next.removed);
                }
                self.at = next.at;
            }
            Kind::Whole => return Some(next),
        }
        self.after = next.after;
        None
    }
}

fn kind(edit: &Edit) -> Kind {
    match edit {
        Edit::Insert(_) => Kind::Typing,
        // An input method gives a letter such as "é" this way.
        Edit::Paste(text) if text.chars().count() == 1 && !text.contains('\n') => Kind::Typing,
        Edit::Backspace | Edit::Delete => Kind::Erasing,
        Edit::Paste(_) | Edit::Enter | Edit::Indent | Edit::Unindent => Kind::Whole,
    }
}

/// The part of `old` that changed, and what it became in `new`. With `ll` for
/// `l` it could be either letter: then it is the one before the `caret`.
fn changed(old: &str, new: &str, caret: usize) -> (Range<usize>, Range<usize>) {
    let same = |a: &u8, b: &u8| a == b;
    let count =
        |pairs: &mut dyn Iterator<Item = (u8, u8)>| pairs.take_while(|(a, b)| same(a, b)).count();
    let shortest = old.len().min(new.len());
    let mut tail = count(&mut old.bytes().rev().zip(new.bytes().rev()))
        .min(shortest)
        .min(new.len() - caret.min(new.len()));
    while !new.is_char_boundary(new.len() - tail) || !old.is_char_boundary(old.len() - tail) {
        tail -= 1;
    }
    let mut head = count(&mut old.bytes().zip(new.bytes())).min(shortest - tail);
    while !new.is_char_boundary(head) || !old.is_char_boundary(head) {
        head -= 1;
    }
    (head..old.len() - tail, head..new.len() - tail)
}

/// Byte offset of a position in `content.text()`.
pub(super) fn offset_of(content: &Content, position: Position) -> usize {
    let mut offset = 0;
    for (i, line) in content.lines().enumerate() {
        if i == position.line {
            return offset + position.column.min(line.text.len());
        }
        offset += line.text.len() + ending(line.ending).len();
    }
    offset
}

/// The position of a byte offset in `content.text()`.
fn position_of(content: &Content, offset: usize) -> Position {
    let mut start = 0;
    let mut last = Position { line: 0, column: 0 };
    for (i, line) in content.lines().enumerate() {
        last = Position {
            line: i,
            column: offset.saturating_sub(start).min(line.text.len()),
        };
        start += line.text.len() + ending(line.ending).len();
        if offset < start {
            break;
        }
    }
    last
}

fn ending(ending: LineEnding) -> &'static str {
    match ending {
        // How `Content::text` writes it.
        LineEnding::None => LineEnding::default().as_str(),
        ending => ending.as_str(),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use iced::widget::text_editor::Motion;

    use super::*;

    struct Editor {
        content: Content,
        history: EditHistory,
    }

    impl Editor {
        fn new(text: &str) -> Self {
            let mut content = Content::with_text(text);
            content.perform(Action::Move(Motion::DocumentEnd));
            let history = EditHistory::new(&content);
            Self { content, history }
        }

        fn act(&mut self, action: Action) {
            self.history.perform(&mut self.content, action);
        }

        fn typed(&mut self, text: &str) {
            for c in text.chars() {
                self.act(Action::Edit(Edit::Insert(c)));
            }
        }

        fn paste(&mut self, text: &str) {
            self.act(Action::Edit(Edit::Paste(Arc::new(text.into()))));
        }

        fn insert(&mut self, range: Range<usize>, with: &str, caret: usize) {
            let content = &mut self.content;
            self.history.insert(content, range, with, caret);
        }

        fn undo(&mut self) -> String {
            self.history.undo(&mut self.content);
            self.content.text()
        }

        fn redo(&mut self) -> String {
            self.history.redo(&mut self.content);
            self.content.text()
        }
    }

    #[test]
    fn typing_is_undone_word_by_word() {
        let mut e = Editor::new("");
        e.typed("SELECT a  FROM");
        assert_eq!(e.undo(), "SELECT a  ");
        assert_eq!(e.undo(), "SELECT ");
        assert_eq!(e.redo(), "SELECT a  ");
        assert_eq!(e.undo(), "SELECT ");
        assert_eq!(e.undo(), "");
        assert_eq!(e.undo(), "", "nothing left");
        for _ in 0..5 {
            e.redo();
        }
        assert_eq!(e.content.text(), "SELECT a  FROM");
    }

    #[test]
    fn a_paste_and_a_new_line_are_steps_of_their_own() {
        let mut e = Editor::new("");
        e.typed("a");
        e.paste("b c");
        e.typed("d");
        e.act(Action::Edit(Edit::Enter));
        e.typed("e");
        assert_eq!(e.undo(), "ab cd\n");
        assert_eq!(e.undo(), "ab cd");
        assert_eq!(e.undo(), "ab c");
        assert_eq!(e.undo(), "a");
    }

    #[test]
    fn erasing_goes_word_by_word_in_both_directions() {
        let mut e = Editor::new("one two");
        for _ in 0..5 {
            e.act(Action::Edit(Edit::Backspace));
        }
        assert_eq!(e.content.text(), "on");
        assert_eq!(e.undo(), "one");
        assert_eq!(e.undo(), "one two");
        e.act(Action::Move(Motion::DocumentStart));
        for _ in 0..5 {
            e.act(Action::Edit(Edit::Delete));
        }
        assert_eq!(e.content.text(), "wo");
        assert_eq!(e.undo(), "two");
        assert_eq!(e.undo(), "one two");
    }

    #[test]
    fn going_elsewhere_starts_a_new_step_but_scrolling_does_not() {
        let mut e = Editor::new("");
        e.typed("ab");
        e.act(Action::Scroll { lines: 1 });
        e.typed("cd");
        assert_eq!(e.undo(), "");
        e.redo();
        e.act(Action::Move(Motion::Left));
        e.act(Action::Move(Motion::Right));
        e.typed("ef");
        assert_eq!(e.undo(), "abcd");
    }

    #[test]
    fn a_replaced_selection_comes_back_selected() {
        let mut e = Editor::new("SELECT 1");
        e.act(Action::SelectAll);
        e.typed("x");
        assert_eq!(e.undo(), "SELECT 1");
        assert_eq!(e.content.selection().as_deref(), Some("SELECT 1"));
        assert_eq!(e.redo(), "x");
        assert_eq!(e.content.selection(), None);
        e.typed("y");
        assert_eq!(e.content.text(), "xy", "the caret is behind it");
    }

    #[test]
    fn a_replaced_word_comes_back_selected() {
        let mut e = Editor::new("SELECT total");
        e.act(Action::SelectWord);
        assert_eq!(e.content.selection().as_deref(), Some("total"));
        e.typed("x");
        assert_eq!(e.undo(), "SELECT total");
        assert_eq!(e.content.selection().as_deref(), Some("total"));
    }

    #[test]
    fn the_caret_returns_to_where_it_was_between_equal_letters() {
        let mut e = Editor::new("aaaa");
        e.act(Action::Move(Motion::DocumentStart));
        e.act(Action::Move(Motion::Right));
        e.typed("aa");
        assert_eq!(e.undo(), "aaaa");
        assert_eq!(e.content.cursor().position.column, 1);
        e.redo();
        assert_eq!(e.content.cursor().position.column, 3);
    }

    #[test]
    fn a_new_edit_drops_what_was_undone_and_a_vain_one_does_not() {
        let mut e = Editor::new("");
        e.typed("a");
        e.undo();
        e.act(Action::Edit(Edit::Backspace));
        assert_eq!(e.redo(), "a");
        e.undo();
        e.typed("b");
        assert_eq!(e.redo(), "b");
    }

    #[test]
    fn only_so_many_steps_are_kept() {
        let mut e = Editor::new("");
        for _ in 0..MAX_STEPS + 10 {
            e.paste("ab");
        }
        for _ in 0..MAX_STEPS + 10 {
            e.undo();
        }
        assert_eq!(e.content.text(), "ab".repeat(10));
    }

    /// Whatever is done, undoing all of it gives every text on the way back,
    /// and redoing it every text on the way forth.
    #[test]
    fn any_series_of_edits_can_be_undone_and_redone() {
        let mut seed = 7_u64;
        let mut random = move |below: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % below as u64) as usize
        };
        let motions = [
            Motion::Left,
            Motion::Right,
            Motion::Up,
            Motion::WordLeft,
            Motion::End,
            Motion::DocumentStart,
        ];
        let pastes = ["é", "x\ny\n", "a\r\nb", "→ ok", "\n", "naïve 日本"];
        for start in ["", "SELECT 1;\nSELECT 'é';\n", "a\r\nb\r\n\r\nc"] {
            for _ in 0..12 {
                let mut e = Editor::new(start);
                let first = e.content.text();
                for _ in 0..80 {
                    let motion = motions[random(motions.len())];
                    e.act(match random(12) {
                        0 | 1 => Action::Move(motion),
                        2 | 3 => Action::Select(motion),
                        4 => Action::SelectWord,
                        5 => Action::SelectLine,
                        6 => Action::Edit(Edit::Enter),
                        7 => Action::Edit(Edit::Backspace),
                        8 => Action::Edit(Edit::Delete),
                        9 => {
                            let text = pastes[random(pastes.len())];
                            Action::Edit(Edit::Paste(Arc::new(text.into())))
                        }
                        _ => Action::Edit(Edit::Insert(['a', ' ', 'é', '('][random(4)])),
                    });
                    assert_eq!(e.history.text, e.content.text());
                }
                let last = e.content.text();
                let mut texts = vec![last.clone()];
                while !e.history.done.is_empty() {
                    let text = e.undo();
                    assert_eq!(e.history.text, text);
                    texts.push(text);
                }
                assert_eq!(texts.pop(), Some(first));
                while let Some(text) = texts.pop() {
                    assert_eq!(e.redo(), text);
                }
                assert_eq!(e.content.text(), last);
            }
        }
    }

    #[test]
    fn an_inserted_suggestion_is_one_step_and_gives_the_caret_back() {
        let mut e = Editor::new("é cou FROM");
        e.act(Action::Move(Motion::DocumentStart));
        for _ in 0..5 {
            e.act(Action::Move(Motion::Right));
        }
        let at = |e: &Editor| offset_of(&e.content, e.content.cursor().position);
        let start = "é ".len();
        let caret = at(&e);
        e.insert(start..start + 3, "COUNT()", start + 6);
        assert_eq!(e.content.text(), "é COUNT() FROM");
        assert_eq!(at(&e), start + 6);
        e.typed("*");
        assert_eq!(e.content.text(), "é COUNT(*) FROM");
        e.undo();
        assert_eq!(e.undo(), "é cou FROM");
        assert_eq!(at(&e), caret);
        assert!(e.content.selection().is_none());
        assert_eq!(e.redo(), "é COUNT() FROM");
        assert_eq!(at(&e), start + 6);
    }
}
