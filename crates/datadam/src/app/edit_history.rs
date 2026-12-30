//! Undo and redo in the SQL editor: iced's text editor has neither.

use std::borrow::Cow;
use std::collections::VecDeque;
use std::ops::Range;

use iced::advanced::text::editor::{Cursor, LineEnding, Position};
use iced::widget::text_editor::{Action, Content, Edit, Motion};

use crate::ui::fill::{Fill, PER_UPDATE, Then, endings, fill, refill};
use crate::ui::highlight::Colours;

const MAX_STEPS: usize = 200;

/// The most lines that one edit may move in the editor: about 1.5 ms.
pub const MAX_MOVED: usize = 500_000;

/// What was edited in one text editor. Only sees what goes through
/// [`EditHistory::perform`]. Large text follows in the editor in pieces: while a
/// [`Fill`] goes on, only [`Fill::go_on`] and scrolling are allowed.
pub struct EditHistory {
    /// The text as it is now, to see what the next edit changes. All of it, also
    /// while the editor does not have all.
    text: String,
    colours: Colours,
    /// The editor that a large edit put aside, for a thread that frees it.
    pub old: Option<Content>,
    /// [`MAX_MOVED`], or less in a test.
    max_moved: usize,
    done: VecDeque<Step>,
    undone: Vec<Step>,
    /// The next edit may still become a part of the last step.
    open: bool,
}

/// One change: at `at`, `removed` made way for `inserted`. All places are in bytes:
/// an editor that starts over can read the line endings before them differently.
struct Step {
    at: usize,
    removed: String,
    inserted: String,
    kind: Kind,
    /// Where the caret was in the old text.
    before: usize,
    /// What was removed was selected.
    selected: bool,
    /// Where the caret is in the new text.
    after: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Typing,
    Erasing,
    /// Always a step of its own.
    Whole,
}

impl EditHistory {
    /// For an editor that got this text.
    pub fn new(text: String) -> Self {
        Self {
            colours: Colours::of_new(&text),
            text,
            old: None,
            max_moved: MAX_MOVED,
            done: VecDeque::new(),
            undone: Vec::new(),
            open: false,
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn colours(&self) -> Colours {
        self.colours
    }

    /// Performs an action on the editor, and remembers what it changed. Gives
    /// what is not in the editor yet.
    pub fn perform(&mut self, content: &mut Content, action: Action) -> Option<Fill> {
        let Action::Edit(edit) = &action else {
            // Going elsewhere ends a step; scrolling does not go anywhere.
            self.open &= matches!(action, Action::Scroll { .. });
            content.perform(action);
            return None;
        };
        let kind = kind(edit);
        let with = inserts(edit);
        if let Some(with) = &with
            && self.takes_long_in(content, with)
        {
            return self.perform_anew(content, with, kind);
        }
        let len = with.map(|with| with.len());
        let before = content.cursor();
        let fill = match action {
            Action::Edit(Edit::Paste(text)) => fill(content, text, Then::Stay),
            action => {
                content.perform(action);
                None
            }
        };
        let after = content.cursor();
        let mut text = content.text();
        let mut caret = offset_of(content, after.position, text.len());
        if let Some(fill) = &fill {
            text.insert_str(caret, fill.rest());
            caret += fill.rest().len();
        }
        let start = len.map(|len| caret.saturating_sub(len));
        let (from, to) = changed(&self.text, &text, caret, start);
        if from.is_empty() && to.is_empty() {
            return fill;
        }
        let selected = before.selection.is_some();
        let step = Step {
            at: from.start,
            before: if selected {
                from.end
            } else if before.position == after.position {
                // It took what was behind it.
                caret
            } else {
                (caret + self.text.len()).saturating_sub(text.len())
            },
            selected,
            after: caret,
            removed: self.text[from].to_string(),
            inserted: text[to].to_string(),
            kind,
        };
        self.text = text;
        self.colours = self.colours.of_edited(&self.text);
        self.remember(step);
        fill
    }

    /// Whether the editor would have to move many lines to put `with` over its
    /// selection. Also when it would have to take many colours away.
    fn takes_long_in(&self, content: &Content, with: &str) -> bool {
        lines_moved_in(content, with) > self.max_moved || self.fades(with)
    }

    /// The same for `with` in the place of so many lines, before so many others.
    fn takes_long(&self, removed: usize, with: &str, after: usize) -> bool {
        lines_moved(removed, with, after) > self.max_moved || self.fades(with)
    }

    fn fades(&self, with: &str) -> bool {
        with.len() > PER_UPDATE && self.colours != Colours::Off
    }

    /// Like [`EditHistory::perform`], but with the text in an empty editor.
    fn perform_anew(&mut self, content: &mut Content, with: &str, kind: Kind) -> Option<Fill> {
        let selected = content.cursor().selection.is_some();
        let (start, end) = take_selection(content);
        let from = offset_of(content, start, self.text.len());
        let to = offset_of(content, end, self.text.len());
        let removed = self.text[from..to].to_string();
        if removed == with {
            content.move_to(Cursor {
                position: end,
                selection: None,
            });
            return None;
        }
        // What is the same at the start did not change: see `changed`.
        let pairs = removed.chars().zip(with.chars());
        let same = pairs.take_while(|(a, b)| a == b);
        let mut same: usize = same.map(|(c, _)| c.len_utf8()).sum();
        let was_in_ending = in_ending(&self.text, from + same);
        self.text.replace_range(from..to, with);
        if same > 0 && (was_in_ending || in_ending(&self.text, from + same)) {
            same -= 1;
        }
        let step = Step {
            at: from + same,
            removed: removed[same..].to_string(),
            inserted: with[same..].to_string(),
            kind,
            before: to,
            selected,
            after: from + with.len(),
        };
        self.remember(step);
        let caret = Then::Offsets {
            position: from + with.len(),
            selection: None,
        };
        self.start_anew(content, caret)
    }

    /// Has the whole text go into an empty editor.
    fn start_anew(&mut self, content: &mut Content, then: Then) -> Option<Fill> {
        self.colours = Colours::of_new(&self.text);
        let (old, fill) = refill(content, self.text.clone().into(), then);
        self.old = Some(old);
        fill
    }

    fn remember(&mut self, mut step: Step) {
        let kind = step.kind;
        if kind == Kind::Erasing && step.removed.chars().nth(1).is_some() {
            // Erasing a selection is one thing, not a series of characters.
            step.kind = Kind::Whole;
        }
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
    pub fn insert(
        &mut self,
        content: &mut Content,
        range: Range<usize>,
        with: &str,
        caret: usize,
    ) -> Option<Fill> {
        let before = content.cursor();
        let selected = before.selection.is_some();
        let before = offset_of(content, before.position, self.text.len());
        let removed = self.text[range.clone()].to_string();
        let then = Then::Offsets {
            position: caret - range.start,
            selection: None,
        };
        let fill = self.replace(content, range.clone(), with, then);
        self.undone.clear();
        self.push(Step {
            at: range.start,
            removed,
            inserted: with.to_string(),
            kind: Kind::Whole,
            before: if selected { range.end } else { before },
            selected,
            after: caret,
        });
        fill
    }

    /// Takes the last step back.
    pub fn undo(&mut self, content: &mut Content) -> Option<Fill> {
        let step = self.done.pop_back()?;
        let range = step.at..step.at + step.inserted.len();
        let then = step.caret(step.before, step.selected);
        let fill = self.replace(content, range, &step.removed, then);
        self.undone.push(step);
        fill
    }

    /// Does the step again that was last undone.
    pub fn redo(&mut self, content: &mut Content) -> Option<Fill> {
        let step = self.undone.pop()?;
        let range = step.at..step.at + step.removed.len();
        let then = step.caret(step.after, false);
        let fill = self.replace(content, range, &step.inserted, then);
        self.done.push_back(step);
        fill
    }

    /// The offsets of `then` are those in `with`.
    fn replace(
        &mut self,
        content: &mut Content,
        range: Range<usize>,
        with: &str,
        then: Then,
    ) -> Option<Fill> {
        self.open = false;
        let removed = endings(&self.text[range.clone()]);
        let after = endings(&self.text[range.end..]);
        if self.takes_long(removed, with, after) {
            self.text.replace_range(range.clone(), with);
            return self.start_anew(content, then.after(range.start));
        }
        let start = position_of(content, range.start, self.text.len());
        let end = if range.is_empty() {
            start
        } else {
            position_of(content, range.end, self.text.len())
        };
        self.text.replace_range(range.clone(), with);
        let (Some(start), Some(end)) = (start, end) else {
            // Within what the editor has as one line ending: it can't go there.
            return self.start_anew(content, then.after(range.start));
        };
        self.colours = self.colours.of_edited(&self.text);
        // As an edit, so that the editor keeps its scroll position.
        content.move_to(Cursor {
            position: end,
            selection: (!range.is_empty()).then_some(start),
        });
        let fill = fill(content, with.to_string().into(), then);
        let rest = fill.as_ref().map_or(0, |fill| fill.rest().len());
        let (there, all) = (content.text(), self.text.as_bytes());
        let at = range.start + with.len() - rest;
        let there = there.as_bytes();
        let right = there.len() + rest == all.len()
            && there[..at] == all[..at]
            && there[at..] == all[at + rest..];
        if !right {
            // The editor made something else of it, such as of a rare line
            // ending. The right text matters more than the scroll position.
            return self.start_anew(content, then.after(range.start));
        }
        fill
    }
}

impl Step {
    /// The caret at this place of the text, for the part of it that goes in.
    fn caret(&self, at: usize, selected: bool) -> Then {
        Then::Offsets {
            position: at.saturating_sub(self.at),
            selection: selected.then_some(0),
        }
    }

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

/// How many lines the editor moves to put `with` over its selection.
pub fn lines_moved_in(content: &Content, with: &str) -> usize {
    let cursor = content.cursor();
    let (a, b) = (cursor.position, cursor.selection.unwrap_or(cursor.position));
    lines_moved(
        a.line.abs_diff(b.line),
        with,
        content.line_count() - 1 - a.line.max(b.line),
    )
}

/// The same for `with` in the place of so many lines, before so many others.
fn lines_moved(removed: usize, with: &str, after: usize) -> usize {
    // The editor removes and inserts lines one by one, and moves those after
    // them each time. It moves what it removes once more. To move one line is
    // what an Enter does.
    let changed = removed + endings(with);
    if changed > 1 {
        changed * after + removed * removed
    } else {
        0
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
/// `l` it could be either letter: then it is the one before the `caret`. `start` is
/// where the edit put its text, when that is known.
fn changed(
    old: &str,
    new: &str,
    caret: usize,
    start: Option<usize>,
) -> (Range<usize>, Range<usize>) {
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
    // Undo puts the caret where a step starts, so not within a line ending.
    let changes = head < old.len().max(new.len()) - tail;
    let more = start.is_some_and(|start| head > start);
    if changes && more && (in_ending(old, head) || in_ending(new, head)) {
        head -= 1;
    }
    (head..old.len() - tail, head..new.len() - tail)
}

/// Whether this is between the two characters of one line ending.
fn in_ending(text: &str, at: usize) -> bool {
    let two = text.as_bytes().get(at.wrapping_sub(1)..=at);
    matches!(two, Some(b"\r\n" | b"\n\r"))
}

/// What the edit puts in the place of the selection. `None` for one that does
/// something else, or nothing.
pub fn inserts(edit: &Edit) -> Option<Cow<'_, str>> {
    match edit {
        Edit::Paste(text) => Some(text.as_str().into()),
        Edit::Enter => Some("\n".into()),
        Edit::Backspace | Edit::Delete => Some("".into()),
        // The editor refuses the other control characters.
        Edit::Insert(c) if c.is_control() && !matches!(c, '\t' | '\n' | '\u{92}') => None,
        Edit::Insert(c) => Some(c.to_string().into()),
        Edit::Indent | Edit::Unindent => None,
    }
}

/// Where the selection starts and ends, or twice where the cursor is. Nothing is
/// selected any more after this.
fn take_selection(content: &mut Content) -> (Position, Position) {
    let cursor = content.cursor();
    let (Some(anchor), Some(selected)) = (cursor.selection, content.selection()) else {
        return (cursor.position, cursor.position);
    };
    // The cursor does not know where a selection by word or by line starts. To go
    // left goes there.
    content.perform(Action::Move(Motion::Left));
    let start = content.cursor().position;
    let end = Position {
        line: cursor.position.line.max(anchor.line),
        column: match selected.rfind('\n') {
            Some(at) => selected.len() - at - 1,
            None => start.column + selected.len(),
        },
    };
    (start, end)
}

/// Byte offset of a position in `content.text()`, which has `len` bytes.
pub(super) fn offset_of(content: &Content, position: Position, len: usize) -> usize {
    let last = content.line_count().saturating_sub(1);
    let size = |i| line_size(content, i);
    if position.line > last {
        return len;
    }
    // From the nearest end.
    let start = if position.line <= last / 2 {
        (0..position.line).map(size).sum()
    } else {
        len.saturating_sub((position.line..=last).map(size).sum())
    };
    let line = content.line(position.line).expect("a line of the editor");
    start + position.column.min(line.text.len())
}

/// The position of a byte offset in `content.text()`, which has `len` bytes. `None`
/// within a line ending.
fn position_of(content: &Content, offset: usize, len: usize) -> Option<Position> {
    let last = content.line_count().saturating_sub(1);
    // Where the line starts. From the nearest end.
    let (mut line, mut start);
    if offset <= len / 2 {
        (line, start) = (0, 0);
        while line < last {
            let next = start + line_size(content, line);
            if offset < next {
                break;
            }
            (line, start) = (line + 1, next);
        }
    } else {
        (line, start) = (last, len.saturating_sub(line_size(content, last)));
        while line > 0 && offset < start {
            line -= 1;
            start = start.saturating_sub(line_size(content, line));
        }
    }
    let column = offset.saturating_sub(start);
    (column <= content.line(line)?.text.len()).then_some(Position { line, column })
}

/// How many bytes a line takes in `content.text()`, which has no ending for the
/// last one.
fn line_size(content: &Content, line: usize) -> usize {
    let last = line + 1 >= content.line_count();
    content.line(line).map_or(0, |l| {
        l.text.len() + if last { 0 } else { ending(l.ending).len() }
    })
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
        /// How many times text went in since the last [`Editor::updates`].
        updates: usize,
    }

    impl Editor {
        fn new(text: &str) -> Self {
            let (mut content, mut fill) = crate::ui::fill::filled(text);
            while fill.as_mut().is_some_and(|f| !f.go_on(&mut content)) {}
            content.perform(Action::Move(Motion::DocumentEnd));
            Self {
                content,
                history: EditHistory::new(text.into()),
                updates: 0,
            }
        }

        /// The same, but every edit that changes lines goes into an empty editor.
        fn anew(text: &str) -> Self {
            let mut editor = Self::new(text);
            editor.history.max_moved = 0;
            editor
        }

        fn finish(&mut self, fill: Option<Fill>) {
            self.updates += 1;
            let Some(mut fill) = fill else { return };
            loop {
                self.updates += 1;
                if fill.go_on(&mut self.content) {
                    return;
                }
            }
        }

        fn updates(&mut self) -> usize {
            std::mem::take(&mut self.updates)
        }

        /// Whether the last edits were done in the editor that was there.
        fn kept(&mut self) -> bool {
            self.history.old.take().is_none()
        }

        fn act(&mut self, action: Action) {
            let fill = self.history.perform(&mut self.content, action);
            self.finish(fill);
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
            let fill = self.history.insert(content, range, with, caret);
            self.finish(fill);
        }

        fn undo(&mut self) -> String {
            let fill = self.history.undo(&mut self.content);
            self.finish(fill);
            self.content.text()
        }

        fn redo(&mut self) -> String {
            let fill = self.history.redo(&mut self.content);
            self.finish(fill);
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

    fn random() -> impl FnMut(usize) -> usize {
        let mut seed = 7_u64;
        move |below: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % below as u64) as usize
        }
    }

    fn any_action(random: &mut impl FnMut(usize) -> usize) -> Action {
        let motions = [
            Motion::Left,
            Motion::Right,
            Motion::Up,
            Motion::WordLeft,
            Motion::End,
            Motion::DocumentStart,
        ];
        let pastes = ["é", "x\ny\n", "a\r\nb", "→ ok", "\n", "naïve 日本"];
        let motion = motions[random(motions.len())];
        match random(12) {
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
        }
    }

    /// Whatever is done, undoing all of it gives every text on the way back,
    /// and redoing it every text on the way forth.
    #[test]
    fn any_series_of_edits_can_be_undone_and_redone() {
        let mut random = random();
        for start in ["", "SELECT 1;\nSELECT 'é';\n", "a\r\nb\r\n\r\nc"] {
            for _ in 0..12 {
                let mut e = Editor::new(start);
                let first = e.content.text();
                for _ in 0..80 {
                    e.act(any_action(&mut random));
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
        let at = |e: &Editor| {
            let text = e.content.text();
            offset_of(&e.content, e.content.cursor().position, text.len())
        };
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

    /// The text, and the bytes where the caret is and where the selection starts.
    fn state(e: &Editor) -> (String, usize, usize) {
        let cursor = e.content.cursor();
        let text = e.content.text();
        let at = |position| offset_of(&e.content, position, text.len());
        let caret = at(cursor.position);
        let anchor = at(cursor.selection.unwrap_or(cursor.position));
        (text, caret, anchor)
    }

    /// What the last step did, and whether more can join it.
    fn steps(e: &Editor) -> String {
        let last = e.history.done.back().map(|s| {
            let caret = (s.before, s.selected, s.after);
            format!("{} {:?} {:?} {caret:?}", s.at, s.removed, s.inserted)
        });
        format!("{} {} {last:?}", e.history.done.len(), e.history.open)
    }

    fn lines(e: &Editor) -> Vec<(String, &'static str)> {
        let lines = e.content.lines();
        lines
            .map(|l| (l.text.to_string(), ending(l.ending)))
            .collect()
    }

    /// Whether "\r" alone or "\n\r" is next to another ending, with only empty lines
    /// between them and "\n" and "\r" taking turns. The text does not say then where
    /// one ending stops. With "\n" and "\r\n" only this never happens.
    fn has_unclear_endings(e: &Editor) -> bool {
        let lines = lines(e);
        let taking_turns = lines.chunk_by(|(_, a), (text, b)| {
            text.is_empty() && a.chars().next_back() != b.chars().next()
        });
        taking_turns.into_iter().any(|row| {
            let other = row.iter().any(|(_, ending)| *ending != row[0].1);
            other && row.iter().any(|(_, e)| matches!(*e, "\r" | "\n\r"))
        })
    }

    /// An edit that starts from an empty editor leaves the same text, cursor and
    /// selection as one in the editor, and so does taking it back.
    #[test]
    fn an_edit_in_an_empty_editor_gives_the_same() {
        let pastes = [
            "p\nq\nr\ns",
            "x\r\ny\r\n",
            "\r\n\r\n",
            "x\ry\r",
            "x\ny\n",
            "\n\n",
            "x\n\ry\n\r",
        ];
        let mut random = random();
        let (mut anew, mut acts, mut unclear) = (0, 0, 0);
        let starts = [
            "",
            "SELECT 1;\nSELECT 'é';\n",
            "a\nb\n\nc",
            "a\r\nb\r\n\r\n\r\nc\r\n",
            "a\rb\r\rc\r",
            "a\n\rb\n\r\n\rc",
            "a\r\n\nb\n\r\nc\n",
        ];
        for start in starts {
            for _ in 0..60 {
                let (mut a, mut b) = (Editor::new(start), Editor::anew(start));
                for _ in 0..60 {
                    let action = match any_action(&mut random) {
                        // cosmic-text goes to a column from before the last edit.
                        Action::Move(Motion::Up) => Action::Move(Motion::WordRight),
                        Action::Select(Motion::Up) => Action::SelectAll,
                        Action::Edit(Edit::Paste(text)) if text.contains(['\r', '\n']) => {
                            let text = pastes[random(pastes.len())];
                            Action::Edit(Edit::Paste(Arc::new(text.into())))
                        }
                        action => action,
                    };
                    let before = state(&a);
                    a.act(action.clone());
                    b.act(action.clone());
                    acts += 1;
                    assert_eq!(state(&a), state(&b), "{action:?} in {before:?}");
                    assert_eq!(b.history.text, b.content.text());
                    assert_eq!(steps(&a), steps(&b), "{action:?} in {before:?}");
                    anew += usize::from(!b.kept());
                    if lines(&a) != lines(&b) {
                        // The caret was right, but from here on the same keys could
                        // do something else. Undo goes on.
                        assert!(has_unclear_endings(&a), "{:?} {:?}", lines(&a), lines(&b));
                        unclear += 1;
                        break;
                    }
                    let (a, b) = (a.content.cursor(), b.content.cursor());
                    assert_eq!(a.position, b.position, "{action:?} in {before:?}");
                }
                while !a.history.done.is_empty() {
                    a.undo();
                    b.undo();
                    assert_eq!(state(&a), state(&b), "undo");
                }
                assert!(b.history.done.is_empty());
                while !a.history.undone.is_empty() {
                    a.redo();
                    b.redo();
                    assert_eq!(state(&a), state(&b), "redo");
                }
            }
        }
        assert!(anew > 500 && acts > 10_000, "{anew} {acts} {unclear}");
    }

    /// The caret is where the next key and Ctrl+Enter do something.
    #[test]
    fn a_large_edit_before_an_empty_line_keeps_the_caret() {
        let text = "SELECT 1;\r\n\r\n".repeat(5_000);
        let (mut a, mut b) = (Editor::new(&text), Editor::new(&text));
        a.history.max_moved = usize::MAX;
        for e in [&mut a, &mut b] {
            e.act(Action::Move(Motion::DocumentStart));
            e.act(Action::Move(Motion::End));
            e.act(Action::Move(Motion::Right));
            assert_eq!(e.content.cursor().position, Position { line: 1, column: 0 });
            e.paste(&"p\n".repeat(100));
        }
        assert!(a.kept() && !b.kept());
        let caret = |line| Position { line, column: 0 };
        for e in [&mut a, &mut b] {
            assert_eq!(e.content.cursor().position, caret(101));
            assert!(e.undo() == text);
            assert_eq!(e.content.cursor().position, caret(1));
            e.redo();
            assert_eq!(e.content.cursor().position, caret(101));
            e.act(Action::Select(Motion::Down));
            e.act(Action::Select(Motion::Down));
            e.paste(&"q\n".repeat(200));
            assert_eq!(e.content.cursor().position, caret(301));
            e.undo();
            let selected = Cursor {
                position: caret(103),
                selection: Some(caret(101)),
            };
            let cursor = e.content.cursor();
            assert_eq!(cursor.position, selected.position);
            assert_eq!(cursor.selection, selected.selection);
            e.redo();
            e.typed("X");
            assert!(e.content.text().contains("q\nX"));
        }
        assert!(state(&a) == state(&b));
        assert!(lines(&a) == lines(&b));
    }

    #[test]
    fn a_selection_by_word_or_line_is_replaced_as_a_whole() {
        for select in [Action::SelectWord, Action::SelectLine] {
            let text = "one two\nthree four\nfive six";
            let (mut a, mut b) = (Editor::new(text), Editor::anew(text));
            for e in [&mut a, &mut b] {
                e.act(Action::Move(Motion::Up));
                e.act(select.clone());
                e.act(Action::Select(Motion::Down));
                e.paste("x\ny\nz");
            }
            assert_eq!(a.content.text(), b.content.text());
            assert!(!b.kept());
            assert_eq!(a.undo(), b.undo());
            assert_eq!(a.content.selection(), b.content.selection());
        }
    }

    const LINE: &str = "SELECT a, b FROM orders;\n";

    #[test]
    fn a_large_edit_goes_in_piece_by_piece_and_stays_one_step() {
        let large = LINE.repeat(20_000);
        let mut e = Editor::new("ab");
        e.act(Action::Move(Motion::Left));
        let fill = e.history.perform(
            &mut e.content,
            Action::Edit(Edit::Paste(Arc::new(large.clone()))),
        );
        assert!(e.history.text() == format!("a{large}b"), "all at once");
        assert!(e.content.text().len() < large.len());
        e.finish(fill);
        assert!(e.content.text() == e.history.text());
        let end = e.content.cursor().position;
        assert_eq!((end.line, end.column), (20_000, 0));
        assert_eq!(e.undo(), "ab");
        assert_eq!(e.content.cursor().position.column, 1);
        assert_eq!(e.undo(), "ab", "it was one step");
        assert!(e.redo() == format!("a{large}b"));
        assert_eq!(e.content.cursor().position, end);
    }

    /// In an empty editor there are no lines to move.
    #[test]
    fn a_large_paste_before_many_lines_is_quick() {
        let mut e = Editor::new(&LINE.repeat(30_000));
        // Small edits stay in the editor, wherever they are.
        e.act(Action::Move(Motion::DocumentStart));
        e.typed("x");
        e.act(Action::Edit(Edit::Enter));
        e.paste("a\nb\n");
        assert!(e.kept());
        e.paste(&LINE.repeat(100));
        assert!(!e.kept());
        assert_eq!(e.content.cursor().position.line, 103);
        e.undo();
        assert!(!e.kept());
        assert_eq!(e.content.cursor().position.line, 3);
        // Nothing comes after the end.
        e.act(Action::Move(Motion::DocumentEnd));
        e.paste(&LINE.repeat(1_000));
        assert!(e.kept());
    }

    #[test]
    fn deleting_all_of_a_large_text_is_quick() {
        let text = LINE.repeat(30_000);
        for edit in [Edit::Backspace, Edit::Delete] {
            let mut e = Editor::new(&text);
            e.act(Action::SelectAll);
            e.updates();
            e.act(Action::Edit(edit));
            assert_eq!(e.content.text(), "");
            assert_eq!((e.kept(), e.updates()), (false, 1));
            assert!(e.undo() == text);
            assert!(!e.kept());
            assert!(e.content.selection().as_deref() == Some(&text));
        }
    }

    #[test]
    fn pasting_the_same_over_a_large_selection_is_no_step() {
        let text = LINE.repeat(2_000);
        let mut e = Editor::new(&text);
        e.typed("x");
        e.undo();
        e.act(Action::SelectAll);
        e.paste(&text);
        assert_eq!(e.content.selection(), None);
        assert_eq!(e.content.cursor().position.line, 2_000);
        assert!(
            e.redo() == format!("{text}x"),
            "what was undone is still there"
        );
    }

    #[test]
    fn a_text_loses_its_colours_when_it_gets_too_long() {
        let mut e = Editor::new("SELECT 1");
        assert_eq!(e.history.colours(), Colours::On);
        e.paste(&LINE.repeat(4_000));
        assert_eq!(e.history.colours(), Colours::Fading);
        assert!(e.kept());
        e.undo();
        assert_eq!(e.history.colours(), Colours::On);
        e.kept();
        e.paste(&LINE.repeat(20_000));
        assert_eq!(e.history.colours(), Colours::Off);
        assert!(!e.kept(), "too much to take the colours from");
        e.typed("x");
        assert_eq!(e.history.colours(), Colours::Off);
    }

    #[test]
    fn offsets_and_positions_are_the_same_from_both_ends() {
        for text in ["", "a", "\n", "ab\r\né\n\nlonger line\r\nx", "a\n\n\n\nb\n"] {
            let e = Editor::new(text);
            let mut line = 0;
            let mut start = 0;
            for (at, c) in text.char_indices().chain([(text.len(), ' ')]) {
                let here = position_of(&e.content, at, text.len());
                if c == '\n' && text[..at].ends_with('\r') {
                    assert!(here.is_none(), "{at} in {text:?}");
                } else {
                    let expected = Position {
                        line,
                        column: at - start,
                    };
                    assert_eq!(here, Some(expected), "{at} in {text:?}");
                    assert_eq!(offset_of(&e.content, expected, text.len()), at);
                }
                if c == '\n' {
                    (line, start) = (line + 1, at + 1);
                }
            }
        }
    }
}
