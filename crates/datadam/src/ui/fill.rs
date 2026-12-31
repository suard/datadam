//! Text that goes into an editor. iced lays a new text out as a whole, and moves
//! every line after the ones that change, so a large text goes in piece by piece.

use std::borrow::Cow;
use std::ops::Deref;
use std::sync::Arc;

use iced::Element;
use iced::advanced::text::editor::{Cursor, LineEnding, Position};
use iced::advanced::widget::Id;
use iced::widget::sensor;
use iced::widget::text_editor::{Action, Content, Edit};

/// The most bytes that go in with one edit.
pub const PIECE: usize = 16 * 1024;
/// The most lines that go in with one edit: each moves those of the same edit.
const PIECE_LINES: usize = 64;
/// The most bytes that go in within one `update`, except for a [`LONG_LINE`].
pub const PER_UPDATE: usize = 256 * 1024;
/// The most lines that go in within one `update`.
pub const LINES_PER_UPDATE: usize = 4 * 1024;
/// The most bytes that go into an editor that was never laid out. It has no
/// height then, and iced lays out every line of it.
pub const AT_ONCE: usize = 4 * 1024;
/// The same in lines, which is more than what is in view.
const LINES_AT_ONCE: usize = 128;
/// From this many bytes on a line goes in as a whole: iced lays out all of a line
/// again whenever it gets longer.
const LONG_LINE: usize = 64 * 1024;

/// How much may still go in within this `update`, over all editors together.
pub struct Room {
    bytes: usize,
    lines: usize,
}

impl Room {
    /// For editors that were never laid out.
    pub fn at_once() -> Self {
        Self {
            bytes: AT_ONCE,
            lines: LINES_AT_ONCE,
        }
    }

    pub fn per_update() -> Self {
        Self {
            bytes: PER_UPDATE,
            lines: LINES_PER_UPDATE,
        }
    }

    pub fn is_used(&self) -> bool {
        self.bytes == 0 || self.lines == 0
    }
}

/// The most lines that one edit may move in the editor: about 1.5 ms.
pub const MAX_MOVED: usize = 500_000;

/// A text editor, and the text that is still going into it. Meanwhile it only scrolls:
/// it goes on where the cursor is.
#[derive(Default)]
pub struct Editor {
    content: Content,
    fill: Option<Box<Fill>>,
    /// What [`Editor::start_over`] put aside.
    old: Option<Content>,
}

/// Only to read it.
impl Deref for Editor {
    type Target = Content;

    fn deref(&self) -> &Content {
        &self.content
    }
}

impl Editor {
    /// With `text`, and the cursor at its start.
    pub fn new(text: &str) -> Self {
        Self::within(Arc::new(text.into()), &mut Room::at_once())
    }

    /// The same for one of several new editors, which share the `room`.
    pub fn within(text: Arc<String>, room: &mut Room) -> Self {
        let mut editor = Self::default();
        editor.start(text, Then::Start, room, true);
        editor
    }

    /// What is not in there yet.
    pub fn fill(&self) -> Option<&Fill> {
        self.fill.as_deref()
    }

    pub fn is_filling(&self) -> bool {
        self.fill.is_some()
    }

    /// Selects or scrolls: this never edits. Only scrolls while it is filling.
    pub(crate) fn look(&mut self, action: Action) {
        let scrolls = matches!(action, Action::Scroll { .. });
        if scrolls || !action.is_edit() && !self.is_filling() {
            self.content.perform(action);
        }
    }

    /// Not while it is filling.
    pub(crate) fn perform(&mut self, action: Action) {
        self.content.perform(action);
    }

    /// Not while it is filling.
    pub(crate) fn move_to(&mut self, cursor: Cursor) {
        self.content.move_to(cursor);
    }

    /// Puts `text` over the selection.
    pub(crate) fn put(&mut self, text: Arc<String>, then: Then) {
        self.start(text, then, &mut Room::per_update(), false);
    }

    /// Goes on with an empty editor, where nothing has to move for `text`. The
    /// old one is for [`Editor::take_old`].
    pub(crate) fn start_over(&mut self, text: Arc<String>, then: Then) {
        self.old = Some(std::mem::take(&mut self.content));
        self.start(text, then, &mut Room::at_once(), true);
    }

    /// The editor that another one replaced, for a thread that frees it: that can
    /// take long.
    pub(crate) fn take_old(&mut self) -> Option<Content> {
        self.old.take()
    }

    pub(crate) fn has_old(&self) -> bool {
        self.old.is_some()
    }

    fn start(&mut self, text: Arc<String>, then: Then, room: &mut Room, waits: bool) {
        let content = &mut self.content;
        let mut fill = Box::new(Fill {
            text,
            done: 0,
            then,
            position: None,
            selection: None,
            id: Id::unique(),
            waits,
        });
        // First what was selected goes, so that the cursor is where the text starts.
        let selected = content.cursor().selection.is_some();
        content.perform(Action::Edit(if selected {
            Edit::Delete
        } else {
            // Changes nothing, but it has the colours start over.
            paste("")
        }));
        fill.find_offsets(content);
        self.fill = (!fill.put(content, room)).then_some(fill);
    }

    /// Puts more of the text with this id in. Says whether that is the one that is
    /// going in.
    pub(crate) fn go_on(&mut self, id: &Id) -> bool {
        let is_it = self.fill().is_some_and(|fill| fill.id() == id);
        if is_it {
            self.go_on_within(&mut Room::per_update());
        }
        is_it
    }

    /// Puts more in. The `room` can be shared with other editors.
    pub(crate) fn go_on_within(&mut self, room: &mut Room) {
        if let Some(fill) = &mut self.fill
            && fill.go_on(&mut self.content, room)
        {
            self.fill = None;
        }
    }

    /// Puts all of the rest in at once.
    pub(crate) fn finish(&mut self) {
        while self.is_filling() {
            self.go_on_within(&mut Room::per_update());
        }
    }
}

/// Text that is still going into an [`Editor`].
pub struct Fill {
    text: Arc<String>,
    /// How much of `text` is in the editor.
    done: usize,
    then: Then,
    /// Where the offsets of `then` are, once they are in the editor.
    position: Option<Position>,
    selection: Option<Position>,
    id: Id,
    /// The editor has to be laid out first.
    waits: bool,
}

/// Where the cursor goes when all is in.
#[derive(Clone, Copy, Debug)]
pub enum Then {
    Start,
    /// Behind the text.
    Stay,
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

impl Fill {
    /// Says whether it is complete.
    fn go_on(&mut self, content: &mut Content, room: &mut Room) -> bool {
        self.waits = false;
        self.put(content, room)
    }

    /// All of it.
    pub fn text(&self) -> &Arc<String> {
        &self.text
    }

    /// What is in the editor by now.
    pub fn done(&self) -> &str {
        &self.text[..self.done]
    }

    /// What is not in the editor yet.
    pub fn rest(&self) -> &str {
        &self.text[self.done..]
    }

    /// Another one for each text.
    pub fn id(&self) -> &Id {
        &self.id
    }

    /// Whether the editor has to be laid out before it goes on.
    pub fn waits(&self) -> bool {
        self.waits
    }

    fn put(&mut self, content: &mut Content, room: &mut Room) -> bool {
        let first = content.cursor().position;
        while room.lines > 0 {
            let end = self.next_piece(room.bytes);
            if end == 0 {
                break;
            }
            let piece = &self.rest()[..end];
            room.lines = room.lines.saturating_sub(endings(piece));
            room.bytes -= end;
            self.put_piece(content, end);
        }
        while !self.waits && self.is_in_long_line() {
            let end = self.rest().find(['\n', '\r']);
            let end = self.until_offset(end.unwrap_or(self.rest().len()));
            if end == 0 {
                break;
            }
            self.put_piece(content, end);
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

    fn put_piece(&mut self, content: &mut Content, end: usize) {
        content.perform(Action::Edit(paste(&self.rest()[..end])));
        self.done += end;
        self.find_offsets(content);
    }

    fn is_in_long_line(&self) -> bool {
        let before = self.done.checked_sub(LONG_LINE);
        before.is_some_and(|start| endings(&self.text.as_bytes()[start..self.done]) == 0)
    }

    fn next_piece(&self, bytes: usize) -> usize {
        let end = self.until_offset(self.rest().len());
        cut(&self.rest()[..end], bytes.min(PIECE))
    }

    /// Where a piece of at most `end` bytes has to stop.
    fn until_offset(&self, end: usize) -> usize {
        let mut rest = &self.rest()[..end];
        // A piece ends where the cursor will go, also between "\r" and "\n": then the
        // editor tells where that is, and has a line there as the user saw it.
        if let Then::Offsets {
            position,
            selection,
        } = self.then
        {
            for at in [Some(position), selection].into_iter().flatten() {
                let at = rest.floor_char_boundary(at.saturating_sub(self.done));
                if at > 0 {
                    rest = &rest[..at];
                }
            }
        }
        rest.len()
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
            Then::Offsets { .. } => content.move_to(Cursor {
                position: self.position.unwrap_or(content.cursor().position),
                selection: self.selection,
            }),
        }
    }
}

/// `editor`. When its fill waits until it is laid out, it then sends `go_on` with the
/// id of that fill.
pub fn filling<'a, Message: Clone + 'a>(
    editor: impl Into<Element<'a, Message>>,
    fill: Option<&Fill>,
    go_on: impl Fn(Id) -> Message,
) -> Element<'a, Message> {
    let waits = fill.filter(|fill| fill.waits()).map(Fill::id);
    // Always there: an editor that gets another place in the tree loses its focus.
    // Also for one that has to be scrolled to: it is laid out like the others.
    let editor = sensor(editor).key(waits.cloned()).anticipate(f32::INFINITY);
    match waits {
        Some(id) => {
            let go_on = go_on(id.clone());
            editor.on_show(move |_| go_on.clone()).into()
        }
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

/// What ends this line in `content.text()`: nothing for the last one.
pub fn ending(content: &Content, line: usize, ending: LineEnding) -> &'static str {
    if line + 1 >= content.line_count() {
        ""
    } else if ending == LineEnding::None {
        LineEnding::default().as_str()
    } else {
        ending.as_str()
    }
}

/// How many lines end in `text`. Too many when some end with two characters.
pub fn endings(text: impl AsRef<[u8]>) -> usize {
    let text = text.as_ref();
    let count = |ending: u8| text.iter().filter(|b| **b == ending).count();
    count(b'\n') + count(b'\r')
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
pub fn lines_moved(removed: usize, with: &str, after: usize) -> usize {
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

/// Where the first piece of `text` ends, at most at `most`: at a character, and
/// not within a line ending. `text` starts where a line ending can start.
fn cut(text: &str, most: usize) -> usize {
    let bytes = text.as_bytes();
    let end = text.floor_char_boundary(most);
    let mut at = 0;
    // Until where "\n\r" is known to be one line ending.
    let mut pairs = 0;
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
        if two && bytes[at] == b'\n' && at >= pairs {
            let taking_turns = taking_turns(&bytes[at..]);
            if taking_turns % 2 == 1 {
                // "\n" and then "\r\n", which it would read as "\n\r" and "\n".
                return at + 1;
            }
            pairs = at + taking_turns;
        }
        if two && at + 1 == end {
            return at;
        }
        at += if two { 2 } else { 1 };
    }
    at
}

/// How many "\n" and "\r" take turns at the start, as far as it looks.
fn taking_turns(bytes: &[u8]) -> usize {
    const FAR: usize = 4 * 1024;
    let next = |two: &&[u8]| matches!(two, [b'\n', b'\r'] | [b'\r', b'\n']);
    let count = 1 + bytes.windows(2).take(FAR).take_while(next).count();
    // Too many to tell: as the editor reads it.
    if count > FAR { FAR } else { count }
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
    fn fill_up(editor: &mut Editor) -> Vec<usize> {
        let mut sizes = vec![editor.text().len()];
        while let Some(id) = editor.fill().map(|fill| fill.id().clone()) {
            assert!(editor.go_on(&id));
            sizes.push(editor.text().len() - sizes.iter().sum::<usize>());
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
            let mut content = Editor::new(&text);
            fill_up(&mut content);
            assert!(content.text() == text, "opened: {start:?}");

            // The lines are the same as when it goes in at once.
            let mut whole: Content = Content::new();
            whole.perform(Action::Edit(paste(&text)));
            assert_eq!(content.line_count(), whole.line_count(), "{start:?}");

            let mut content = Editor::default();
            content.perform(Action::Edit(paste("[old]")));
            content.perform(Action::Move(Motion::Left));
            for _ in 0..3 {
                content.perform(Action::Select(Motion::Left));
            }
            content.put(Arc::new(text.clone()), Then::Stay);
            fill_up(&mut content);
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
            // "\n" and "\r\n", but "\n\r" twice.
            ("\n\r\n", 3, 1),
            ("\n\r\n\r", 4, 4),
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
        let mut content = Editor::default();
        content.put(Arc::new(text.clone()), Then::Stay);
        let sizes = fill_up(&mut content);
        assert_eq!(sizes.len(), 3, "{sizes:?}");
        assert!(sizes.iter().all(|s| *s <= PER_UPDATE), "{sizes:?}");
        assert!(content.text() == text);
    }

    #[test]
    fn one_update_takes_only_so_many_lines() {
        let text = "a\n".repeat(LINES_PER_UPDATE * 5 / 2);
        let mut content = Editor::default();
        content.put(Arc::new(text.clone()), Then::Stay);
        let sizes = fill_up(&mut content);
        assert_eq!(sizes.len(), 3, "{sizes:?}");
        assert!(content.text() == text);
    }

    /// It would be laid out as a whole after each `update`.
    #[test]
    fn a_long_line_goes_in_as_a_whole() {
        let line = "é".repeat(2 * PER_UPDATE);
        let text = format!("a\n{line}\r\nb");
        let mut content = Editor::new(&text);
        let sizes = fill_up(&mut content);
        assert_eq!(sizes[0], AT_ONCE);
        assert!(sizes.len() <= 3, "{sizes:?}");
        assert!(content.text() == text);

        // The cursor can go within it.
        let mut content = Editor::default();
        let then = Then::Offsets {
            position: 2 + 2 * PER_UPDATE,
            selection: Some(4),
        };
        content.put(Arc::new(text.clone()), then);
        fill_up(&mut content);
        assert!(content.text() == text);
        let at = |column| Position { line: 1, column };
        assert_eq!(content.cursor().position, at(2 * PER_UPDATE));
        assert_eq!(content.cursor().selection, Some(at(2)));
    }

    #[test]
    fn editors_share_the_room() {
        let text = Arc::new("x".repeat(AT_ONCE / 2 + 1));
        let mut room = Room::at_once();
        let first = Editor::within(text.clone(), &mut room);
        let mut second = Editor::within(text.clone(), &mut room);
        assert!(!first.is_filling() && room.is_used());
        assert_eq!(second.text().len(), AT_ONCE / 2 - 1);
        let fill = second.fill().expect("no room for all");
        assert_eq!(fill.done(), second.text());
        assert!(fill.waits());
        second.go_on_within(&mut Room::per_update());
        assert!(!second.is_filling());
        assert!(second.text() == *text);
    }

    #[test]
    fn a_new_editor_waits_until_it_is_laid_out() {
        let content = Editor::new(&"x".repeat(AT_ONCE));
        assert!(!content.is_filling());
        assert_eq!(content.text().len(), AT_ONCE);
        let mut content = Editor::new(&"x".repeat(AT_ONCE + 1));
        assert!(content.fill().expect("more than fits").waits());
        assert_eq!(fill_up(&mut content), [AT_ONCE, 1]);

        let content = Editor::new(&"a\n".repeat(LINES_AT_ONCE + 1));
        assert!(content.fill().is_some_and(Fill::waits));
        assert_eq!(content.line_count(), LINES_AT_ONCE + 1);
    }

    #[test]
    fn the_cursor_ends_at_the_start() {
        for size in [10, 3 * PIECE] {
            let mut content = Editor::new(&"a\n".repeat(size / 2));
            fill_up(&mut content);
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
            let mut content = Editor::default();
            let then = Then::Offsets {
                position: offset(position) - 7,
                selection: Some(offset(selection) - 7),
            };
            content.start_over(Arc::new(text.clone()), then.after(7));
            fill_up(&mut content);
            assert_eq!(content.cursor().position, at(position));
            assert_eq!(content.cursor().selection, Some(at(selection)));
        }
    }
}
