//! Text that goes into an editor. iced lays a new text out as a whole, and moves
//! every line after the ones that change, so a large text goes in piece by piece.

use std::sync::Arc;

use iced::Element;
use iced::advanced::text::editor::{Cursor, Position};
use iced::advanced::widget::Id;
use iced::widget::sensor;
use iced::widget::text_editor::{Action, Content, Edit};

/// The most bytes that go in with one edit.
pub const PIECE: usize = 16 * 1024;
/// The most lines that go in with one edit: each moves those of the same edit.
const PIECE_LINES: usize = 64;
/// The most bytes that go in within one `update`.
pub const PER_UPDATE: usize = 256 * 1024;
/// The most lines that go in within one `update`.
pub const LINES_PER_UPDATE: usize = 8 * 1024;
/// The most bytes that go into an editor that was never laid out. It has no
/// height then, and iced lays out every line of it.
pub const AT_ONCE: usize = 4 * 1024;
/// The same in lines, which is more than what is in view.
const LINES_AT_ONCE: usize = 128;

/// Text that is still going into an editor. The cursor of the editor is where it
/// goes on, so nothing may move that or change the text meanwhile.
pub struct Fill {
    text: Arc<String>,
    /// How much of `text` is in the editor.
    done: usize,
    then: Then,
    /// Where the offsets of `then` are, once they are in the editor.
    position: Option<Position>,
    selection: Option<Position>,
    /// The editor has to be laid out first. Another one each time.
    waits: Option<Id>,
}

/// Where the cursor goes when all is in.
#[derive(Clone, Copy, Debug)]
pub enum Then {
    Start,
    /// Behind the text.
    Stay,
    At(Cursor),
    /// At these bytes of the text that goes in.
    Offsets {
        position: usize,
        selection: Option<usize>,
    },
}

impl Then {
    /// For a text that has `bytes` more in front.
    pub fn after(self, bytes: usize) -> Self {
        match self {
            Self::Offsets {
                position,
                selection,
            } => Self::Offsets {
                position: position + bytes,
                selection: selection.map(|at| at + bytes),
            },
            other => other,
        }
    }
}

/// Puts `text` over the selection. `None`: complete.
pub fn fill(content: &mut Content, text: Arc<String>, then: Then) -> Option<Fill> {
    start(content, text, then, PER_UPDATE, LINES_PER_UPDATE)
}

/// A new editor with `text`, and the cursor at its start.
pub fn filled(text: &str) -> (Content, Option<Fill>) {
    let mut content = Content::new();
    let fill = start_new(&mut content, Arc::new(text.into()), Then::Start);
    (content, fill)
}

/// Starts over with an empty editor, where nothing has to move for `text`. Also
/// gives the old one: to free it can take long.
pub fn refill(content: &mut Content, text: Arc<String>, then: Then) -> (Content, Option<Fill>) {
    let old = std::mem::take(content);
    let fill = start_new(content, text, then);
    (old, fill)
}

fn start_new(content: &mut Content, text: Arc<String>, then: Then) -> Option<Fill> {
    let mut fill = start(content, text, then, AT_ONCE, LINES_AT_ONCE)?;
    fill.waits = Some(Id::unique());
    Some(fill)
}

fn start(
    content: &mut Content,
    text: Arc<String>,
    then: Then,
    bytes: usize,
    lines: usize,
) -> Option<Fill> {
    let mut fill = Fill {
        text,
        done: 0,
        then,
        position: None,
        selection: None,
        waits: None,
    };
    // First what was selected goes, so that the cursor is where the text starts.
    let selected = content.cursor().selection.is_some();
    content.perform(Action::Edit(if selected {
        Edit::Delete
    } else {
        // Changes nothing, but it has the colours start over.
        paste("")
    }));
    fill.find_offsets(content);
    (!fill.put(content, bytes, lines)).then_some(fill)
}

impl Fill {
    /// Says whether it is complete.
    pub fn go_on(&mut self, content: &mut Content) -> bool {
        self.waits = None;
        self.put(content, PER_UPDATE, LINES_PER_UPDATE)
    }

    /// What is not in the editor yet.
    pub fn rest(&self) -> &str {
        &self.text[self.done..]
    }

    /// Set while the editor has to be laid out before it goes on.
    pub fn waits(&self) -> Option<&Id> {
        self.waits.as_ref()
    }

    fn put(&mut self, content: &mut Content, mut bytes: usize, mut lines: usize) -> bool {
        let first = content.cursor().position;
        while lines > 0 {
            let end = self.next_piece(bytes);
            if end == 0 {
                break;
            }
            let piece = &self.rest()[..end];
            lines = lines.saturating_sub(endings(piece));
            bytes -= end;
            content.perform(Action::Edit(paste(piece)));
            self.done += end;
            self.find_offsets(content);
        }
        // iced only remembers where the last edit was, and colours from there on.
        let here = content.cursor().position;
        move_to(content, first);
        content.perform(Action::Edit(paste("")));
        move_to(content, here);
        let complete = self.done == self.text.len();
        if complete {
            self.place_cursor(content);
        }
        complete
    }

    fn next_piece(&self, bytes: usize) -> usize {
        let rest = self.rest();
        let mut end = cut(rest, bytes.min(PIECE));
        // A piece ends where the cursor will go: then the editor tells where that is.
        if let Then::Offsets {
            position,
            selection,
        } = self.then
        {
            for at in [Some(position), selection].into_iter().flatten() {
                let at = at.saturating_sub(self.done);
                if at > 0 && at < end && cut(rest, at) == at {
                    end = at;
                }
            }
        }
        end
    }

    fn find_offsets(&mut self, content: &Content) {
        if let Then::Offsets {
            position,
            selection,
        } = self.then
        {
            let here = |at: usize| (at <= self.done).then(|| content.cursor().position);
            self.position = self.position.or_else(|| here(position));
            self.selection = self.selection.or_else(|| here(selection?));
        }
    }

    fn place_cursor(&self, content: &mut Content) {
        match self.then {
            Then::Stay => {}
            Then::Start => move_to(content, Position { line: 0, column: 0 }),
            Then::At(cursor) => content.move_to(Cursor {
                position: within(content, cursor.position),
                selection: cursor.selection.map(|at| within(content, at)),
            }),
            Then::Offsets { .. } => content.move_to(Cursor {
                position: self.position.unwrap_or(content.cursor().position),
                selection: self.selection,
            }),
        }
    }
}

/// `editor`, which sends `go_on` once it is laid out when its fill waits for that.
pub fn filling<'a, Message: Clone + 'a>(
    editor: impl Into<Element<'a, Message>>,
    fill: Option<&Fill>,
    go_on: Message,
) -> Element<'a, Message> {
    let waits = fill.and_then(Fill::waits);
    // Always there: an editor that gets another place in the tree loses its focus.
    let editor = sensor(editor).key(waits.cloned());
    match waits {
        Some(_) => editor.on_show(move |_| go_on.clone()).into(),
        None => editor.into(),
    }
}

fn paste(text: &str) -> Edit {
    Edit::Paste(Arc::new(text.into()))
}

fn move_to(content: &mut Content, position: Position) {
    content.move_to(Cursor {
        position,
        selection: None,
    });
}

/// The nearest position that is there: iced panics on others.
fn within(content: &Content, position: Position) -> Position {
    let line = position.line.min(content.line_count().saturating_sub(1));
    let text = content.line(line).map(|l| l.text).unwrap_or_default();
    Position {
        line,
        column: text.floor_char_boundary(position.column),
    }
}

/// How many lines end in `text`. Too many when some end with two characters.
pub fn endings(text: &str) -> usize {
    let count = |ending: u8| text.bytes().filter(|b| *b == ending).count();
    count(b'\n') + count(b'\r')
}

/// Where the first piece of `text` ends, at most at `most`: at a character, and
/// not within a line ending. `text` starts where a line ending can start.
fn cut(text: &str, most: usize) -> usize {
    let bytes = text.as_bytes();
    let end = text.floor_char_boundary(most);
    let mut at = 0;
    for _ in 0..PIECE_LINES {
        let Some(found) = bytes[at..end]
            .iter()
            .position(|b| matches!(b, b'\n' | b'\r'))
        else {
            return end;
        };
        at += found;
        // The editor reads "\r\n" and "\n\r" as one line ending.
        let two = matches!(bytes.get(at + 1), Some(b'\n' | b'\r')) && bytes[at] != bytes[at + 1];
        if two && at + 1 == end {
            return at;
        }
        at += if two { 2 } else { 1 };
    }
    at
}

#[cfg(test)]
mod tests {
    use iced::widget::text_editor::Motion;

    use super::*;

    const RARE: [&str; 8] = [
        "",
        "a\n",
        "a\r\nb",
        "a\rb",
        "a\n\rb",
        "\t",
        "a\u{2028}b",
        "e\u{301}\u{200d}🦀",
    ];

    /// How the text grew with each `update`, the first included.
    fn fill_up(content: &mut Content, fill: Option<Fill>) -> Vec<usize> {
        let mut sizes = vec![content.text().len()];
        if let Some(mut fill) = fill {
            loop {
                let done = fill.go_on(content);
                sizes.push(content.text().len() - sizes.iter().sum::<usize>());
                if done {
                    break;
                }
            }
        }
        sizes
    }

    #[test]
    fn what_goes_in_comes_out() {
        let mut texts: Vec<String> = RARE.map(String::from).into();
        for rare in RARE.iter().filter(|r| !r.is_empty()) {
            // Each of its bytes falls on a border between two pieces.
            for before in 0..=rare.len() {
                let mut text = "x".repeat(PIECE - before);
                text += rare;
                text += &"y".repeat(2 * PIECE - text.len() - before);
                text += rare;
                text += &"z".repeat(3 * PIECE - text.len());
                texts.push(text);
            }
            texts.push(rare.repeat(3 * PIECE / rare.len()));
        }
        for text in texts {
            let start = text.chars().take(9).collect::<String>();
            let (mut content, fill) = filled(&text);
            fill_up(&mut content, fill);
            assert!(content.text() == text, "opened: {start:?}");

            // The lines are the same as when it goes in at once.
            let mut whole: Content = Content::new();
            whole.perform(Action::Edit(paste(&text)));
            assert_eq!(content.line_count(), whole.line_count(), "{start:?}");

            let mut content = Content::new();
            content.perform(Action::Edit(paste("[old]")));
            content.perform(Action::Move(Motion::Left));
            for _ in 0..3 {
                content.perform(Action::Select(Motion::Left));
            }
            let fill = super::fill(&mut content, Arc::new(text.clone()), Then::Stay);
            fill_up(&mut content, fill);
            assert!(content.text() == format!("[{text}]"), "pasted: {start:?}");
            content.perform(Action::Edit(Edit::Insert('!')));
            assert!(content.text() == format!("[{text}!]"), "{start:?}");
        }
    }

    #[test]
    fn a_piece_ends_between_line_endings() {
        for (text, most, end) in [
            ("a\r\nb", 2, 1),
            ("a\r\nb", 3, 3),
            ("a\n\rb", 2, 1),
            ("\n\r\n", 2, 2),
            ("\r\r\n", 1, 1),
            ("\r\r\n", 2, 1),
            ("aé", 2, 1),
        ] {
            assert_eq!(cut(text, most), end, "{text:?} at {most}");
        }
        assert_eq!(cut(&"a\n".repeat(100), PIECE), 2 * PIECE_LINES);
    }

    #[test]
    fn one_update_takes_at_most_256_kb() {
        let text = "x".repeat(79) + "\n";
        let text = text.repeat(600 * 1024 / text.len());
        let mut content = Content::new();
        let fill = super::fill(&mut content, Arc::new(text.clone()), Then::Stay);
        let sizes = fill_up(&mut content, fill);
        assert_eq!(sizes.len(), 3, "{sizes:?}");
        assert!(sizes.iter().all(|s| *s <= PER_UPDATE), "{sizes:?}");
        assert!(content.text() == text);
    }

    #[test]
    fn one_update_takes_only_so_many_lines() {
        let text = "a\n".repeat(LINES_PER_UPDATE * 5 / 2);
        let mut content = Content::new();
        let fill = super::fill(&mut content, Arc::new(text.clone()), Then::Stay);
        let sizes = fill_up(&mut content, fill);
        assert_eq!(sizes.len(), 3, "{sizes:?}");
        assert!(content.text() == text);
    }

    #[test]
    fn a_new_editor_waits_until_it_is_laid_out() {
        let (content, fill) = filled(&"x".repeat(AT_ONCE));
        assert!(fill.is_none());
        assert_eq!(content.text().len(), AT_ONCE);
        let (mut content, fill) = filled(&"x".repeat(AT_ONCE + 1));
        let mut fill = fill.expect("more than fits");
        assert!(fill.waits().is_some());
        assert_eq!(content.text().len(), AT_ONCE);
        assert!(fill.go_on(&mut content));
        assert_eq!(content.text().len(), AT_ONCE + 1);

        let (content, fill) = filled(&"a\n".repeat(LINES_AT_ONCE + 1));
        assert!(fill.is_some_and(|fill| fill.waits().is_some()));
        assert_eq!(content.line_count(), LINES_AT_ONCE + 1);
    }

    #[test]
    fn the_cursor_ends_at_the_start() {
        for size in [10, 3 * PIECE] {
            let (mut content, fill) = filled(&"a\n".repeat(size / 2));
            fill_up(&mut content, fill);
            let cursor = content.cursor();
            assert_eq!(cursor.position, Position { line: 0, column: 0 });
            assert_eq!(cursor.selection, None);
        }
    }

    #[test]
    fn the_cursor_ends_at_the_offsets() {
        let text = "é\r\nab\n".repeat(PIECE);
        let line = "é\r\nab\n".len();
        let at = |n: usize| Position {
            line: 2 * n + 1,
            column: 1,
        };
        let offset = |n: usize| n * line + "é\r\na".len();
        for (position, selection) in [(3, 9_000), (9_000, 3)] {
            let mut content = Content::new();
            let then = Then::Offsets {
                position: offset(position) - 7,
                selection: Some(offset(selection) - 7),
            };
            let (_, fill) = refill(&mut content, Arc::new(text.clone()), then.after(7));
            fill_up(&mut content, fill);
            assert_eq!(content.cursor().position, at(position));
            assert_eq!(content.cursor().selection, Some(at(selection)));
        }
    }

    #[test]
    fn a_cursor_that_is_not_there_goes_to_the_nearest_place() {
        for (line, column, expect) in [(0, 1, (0, 0)), (0, 9, (0, 2)), (7, 7, (1, 1))] {
            let mut content = Content::new();
            let cursor = Cursor {
                position: Position { line, column },
                selection: None,
            };
            let text = Arc::new("é\na".to_string());
            assert!(fill(&mut content, text, Then::At(cursor)).is_none());
            let Position { line, column } = content.cursor().position;
            assert_eq!((line, column), expect);
        }
    }
}
