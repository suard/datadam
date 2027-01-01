//! The log panel. Only the lines in view are built, and those can take more than
//! one row. To know where a line is, the rows of all lines above it are counted:
//! this does its own wrapping, as laying out so much text takes far too long.

use std::cell::RefCell;
use std::collections::VecDeque;

use iced::widget::Id;
use iced::widget::{container, responsive, scrollable, text};
use iced::{Element, Fill, Point, Rectangle, Size};

use crate::app::{App, Message};
use crate::ui::format::lines;
use crate::ui::in_view::{self, Item};
use crate::ui::log_selection::{Lines, Place, Selectable, Selection};
use crate::ui::style;
use crate::ui::text_width::char_width;

const TEXT: f32 = style::size::SMALL;
/// iced gives a row of text 1.3 times its size.
const ROW_HEIGHT: f32 = TEXT * 1.3;
/// Rows built above and below those in view, so fast scrolling looks smooth.
const ROWS_AROUND: f32 = 5.0;

/// Where the log is scrolled to, and how many rows its lines take.
#[derive(Default)]
pub struct LogView {
    /// From the end, where it stays when lines come.
    pub from_end: f32,
    /// How many lines there have been: the number of the next one.
    pub logged: u64,
    /// `None` when something else was clicked last.
    pub selection: Option<Selection>,
    counted: RefCell<Counted>,
}

pub fn scroll_id() -> Id {
    Id::new("log")
}

/// The lines of the log with their numbers.
pub fn numbered(app: &App) -> Lines<'_> {
    Lines {
        lines: &app.log,
        first: app.log_view.logged.wrapping_sub(app.log.len() as u64),
    }
}

/// Rows per line for one width. A frame counts only those of new lines.
#[derive(Default)]
struct Counted {
    width: f32,
    logged: u64,
    rows: VecDeque<usize>,
}

impl Counted {
    fn follow(&mut self, log: &[String], logged: u64, width: f32) {
        let new = usize::try_from(logged - self.logged).unwrap_or(usize::MAX);
        let same = self.width == width && new <= log.len();
        let kept = if same { log.len() - new } else { 0 };
        if kept > self.rows.len() || new == 0 && kept < self.rows.len() {
            // Not only lines at the end came, and at the start went.
            self.rows.clear();
        }
        let kept = kept.min(self.rows.len());
        self.rows.drain(..self.rows.len() - kept);
        self.rows
            .extend(log[kept..].iter().map(|line| rows(line, width).len()));
        self.width = width;
        self.logged = logged;
    }
}

pub fn view(app: &App) -> Element<'_, Message> {
    let lines = responsive(move |size| {
        let InView {
            content,
            selected,
            scrolled,
            furthest,
        } = lines_in_view(app, size);
        let content = scrollable(content)
            .id(scroll_id())
            .anchor_bottom()
            .on_scroll(|viewport| Message::LogScrolled(viewport.absolute_offset().y))
            .width(Fill)
            .height(Fill);
        Element::new(Selectable {
            content: content.into(),
            place_at: Box::new(move |point| place_at(app, size.width, point)),
            selected,
            active: app.log_view.selection.is_some(),
            scrolled,
            furthest,
        })
    });
    lines.into()
}

struct InView<'a> {
    content: Element<'a, Message>,
    /// The parts of it that are selected, from the top left of the panel.
    selected: Vec<Rectangle>,
    /// How far it is scrolled from the top, and how far it can be.
    scrolled: f32,
    furthest: f32,
}

fn lines_in_view(app: &App, size: Size) -> InView<'_> {
    let LogView {
        from_end,
        logged,
        ref counted,
        selection,
    } = app.log_view;
    let mut counted = counted.borrow_mut();
    counted.follow(&app.log, logged, size.width);
    let height = |rows: usize| rows as f32 * ROW_HEIGHT;
    let all = height(counted.rows.iter().sum());
    let furthest = (all - size.height).max(0.0);
    let y = (furthest - from_end).max(0.0);
    let around = ROWS_AROUND * ROW_HEIGHT;
    let (from, to) = (y - around, y + size.height + around);

    // The newest line lights up, so you see that something was logged.
    let flash = 1.0 - app.motion.progress(app.log_at, 1500);
    let last = app.log.len().saturating_sub(1);
    let first_number = logged.wrapping_sub(app.log.len() as u64);
    let mut items = Vec::new();
    let mut selected = Vec::new();
    let mut above = 0;
    for (i, (line, &count)) in app.log.iter().zip(&counted.rows).enumerate() {
        let at = height(above);
        above += count;
        if height(above) <= from || at >= to {
            continue;
        }
        let number = first_number.wrapping_add(i as u64);
        if let Some(selection) = &selection {
            let bytes = selection.bytes_of(number, line.len());
            // An empty line in between is selected too.
            let whole = selection.goes_on_after(number);
            let parts = selected_parts(line, size.width, bytes, whole);
            selected.extend(parts.map(|part| Rectangle {
                y: part.y + at - y,
                ..part
            }));
        }
        let shown = if count == 1 {
            text(line)
        } else {
            text(rows(line, size.width).join("\n"))
        };
        let shown = shown.size(TEXT).font(style::MONO);
        let shown = shown.wrapping(text::Wrapping::None);
        let line = container(shown).width(Fill).height(height(count));
        let line = if i == last && flash > 0.0 {
            line.style(style::flash(flash))
        } else {
            line
        };
        items.push(Item {
            key: number,
            at,
            content: line.into(),
        });
    }
    InView {
        content: container(in_view::lines(all, items)).width(Fill).into(),
        selected,
        scrolled: y,
        furthest,
    }
}

/// Where each row of a line starts in it.
fn rows_at(line: &str, width: f32) -> impl Iterator<Item = (usize, &str)> {
    let start = line.as_ptr() as usize;
    // They are parts of the line itself.
    let rows = rows(line, width).into_iter();
    rows.map(move |row| (row.as_ptr() as usize - start, row))
}

fn width_of(text: &str) -> f32 {
    WIDTHS.with_borrow_mut(|widths| text.chars().map(|c| mono_width(c, widths)).sum::<f32>()) * TEXT
}

/// What to draw behind these bytes of a line, from its top left. `whole` when the
/// next line is selected too: then there is a bit more at the end.
fn selected_parts(
    line: &str,
    width: f32,
    bytes: std::ops::Range<usize>,
    whole: bool,
) -> impl Iterator<Item = Rectangle> {
    let last = line.len();
    rows_at(line, width)
        .enumerate()
        .filter_map(move |(i, (start, row))| {
            let from = bytes.start.clamp(start, start + row.len());
            let to = bytes.end.clamp(start, start + row.len());
            let x = width_of(&line[start..from]);
            let mut wide = width_of(&line[from..to]);
            if whole && start + row.len() == last {
                wide += width_of(" ");
            }
            (wide > 0.0).then_some(Rectangle {
                x,
                y: i as f32 * ROW_HEIGHT,
                width: wide,
                height: ROW_HEIGHT,
            })
        })
}

/// The place in the log nearest to a point in all its rows, for one width.
fn place_at(app: &App, width: f32, point: Point) -> Option<Place> {
    let lines = numbered(app);
    let mut row = (point.y / ROW_HEIGHT).max(0.0) as usize;
    let counted = app.log_view.counted.borrow();
    for ((line, &count), number) in lines.lines.iter().zip(&counted.rows).zip(lines.first..) {
        if row < count {
            let (start, text) = rows_at(line, width).nth(row)?;
            let byte = start + byte_at(text, point.x);
            return Some(Place { line: number, byte });
        }
        row -= count;
    }
    // Below the last line.
    let byte = lines.lines.last()?.len();
    let line = lines.first + lines.lines.len() as u64 - 1;
    Some(Place { line, byte })
}

/// The place between two characters that is nearest to `x`.
fn byte_at(row: &str, x: f32) -> usize {
    let mut before = 0.0;
    WIDTHS.with_borrow_mut(|widths| {
        for (i, c) in row.char_indices() {
            let wide = mono_width(c, widths) * TEXT;
            if x < before + wide / 2.0 {
                return i;
            }
            before += wide;
        }
        row.len()
    })
}

/// The rows that a line takes: broken after a space, or within a word that is
/// wider than a row.
fn rows(line: &str, width: f32) -> Vec<&str> {
    let room = width / TEXT;
    WIDTHS.with_borrow_mut(|widths| {
        if let Some(wide) = same_width(line, widths) {
            return rows_of_same(line, (room / wide) as usize);
        }
        let rows = lines(line).flat_map(|line| rows_of(line, room, widths));
        rows.collect()
    })
}

fn rows_of<'a>(line: &'a str, room: f32, widths: &mut [f32]) -> Vec<&'a str> {
    let mut rows = Vec::new();
    let mut start = 0;
    let mut taken = 0.0;
    // Behind the last space, and how much of the row is before it.
    let mut space = (0, 0.0);
    for (i, c) in line.char_indices() {
        let wide = mono_width(c, widths);
        // A space at the end of a row may stick out.
        while taken + wide > room && c != ' ' && i > start {
            let (end, before) = if space.0 > start { space } else { (i, taken) };
            rows.push(&line[start..end]);
            start = end;
            taken -= before;
        }
        taken += wide;
        if c == ' ' {
            space = (i + 1, taken);
        }
    }
    rows.push(&line[start..]);
    rows
}

/// The width of each character of `line`, if that is the same for all of them and it
/// is one line. In a monospaced font only a few are wider or narrower.
fn same_width(line: &str, widths: &mut [f32]) -> Option<f32> {
    // Looks at every byte, which is faster than to stop at the first other one.
    let control = |found, b: u8| found | (b < b' ') | (b == 0x7f);
    if line.bytes().fold(false, control) {
        return None;
    }
    let wide = mono_width('x', widths);
    // A space is measured in another way, which rounds differently.
    let mut same = |c| (mono_width(c, widths) - wide).abs() < wide * 1e-4;
    let all = (' '..='~').all(&mut same)
        && (line.is_ascii() || line.chars().all(|c| c.is_ascii() || same(c)));
    (all && wide > 0.0).then_some(wide)
}

/// [`rows_of`] for a line whose characters are all as wide, with room for `fits` of
/// them. It looks only at the ends of the rows.
fn rows_of_same(line: &str, fits: usize) -> Vec<&str> {
    let fits = fits.max(1);
    let mut rows = Vec::new();
    let mut rest = line;
    loop {
        // The first one that does not fit: a space may stick out.
        let row = rest.as_bytes().get(..fits);
        let full = match row {
            Some(row) if row.is_ascii() => fits,
            _ => rest.char_indices().nth(fits).map_or(rest.len(), |(i, _)| i),
        };
        let behind = rest[full..].trim_start_matches(' ');
        if behind.is_empty() {
            rows.push(rest);
            return rows;
        }
        let over = rest.len() - behind.len();
        let end = rest[..over].rfind(' ').map_or(over, |space| space + 1);
        rows.push(&rest[..end]);
        rest = &rest[end..];
    }
}

/// Characters below this one have a place in the table.
const COMMON: usize = 0x1_0000;

thread_local! {
    /// How wide each is in [`style::MONO`], for a text of size 1, once it is known.
    /// Another width of the panel asks for every character of the log.
    static WIDTHS: RefCell<Vec<f32>> = RefCell::new(vec![f32::NAN; COMMON]);
}

fn mono_width(c: char, widths: &mut [f32]) -> f32 {
    match widths.get_mut(c as usize) {
        Some(width) if !width.is_nan() => *width,
        place => {
            let width = char_width(c, style::MONO) as f32;
            if let Some(place) = place {
                *place = width;
            }
            width
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Room for so many characters.
    fn wide(chars: usize) -> f32 {
        crate::ui::text_width::tests::fonts();
        (chars as f32 + 0.5) * char_width('x', style::MONO) as f32 * TEXT
    }

    #[test]
    fn a_line_breaks_between_words_and_within_a_long_one() {
        let ten = wide(10);
        assert_eq!(rows("", ten), [""]);
        assert_eq!(rows("0123456789", ten), ["0123456789"]);
        assert_eq!(rows("0123456789 ab", ten), ["0123456789 ", "ab"]);
        assert_eq!(rows("one two three", ten), ["one two ", "three"]);
        assert_eq!(
            rows("a 0123456789abc d", ten),
            ["a ", "0123456789", "abc d"]
        );
        assert_eq!(rows("a\nb\n\nc", ten), ["a", "b", "", "c"]);
        // As iced does: each of these is one end of a line.
        assert_eq!(
            rows("a\rb\r\nc\n\rd\r\re", ten),
            ["a", "b", "c", "d", "", "e"]
        );
        assert_eq!(rows("éééééééééééé é", ten), ["éééééééééé", "éé é"]);
        assert_eq!(rows("abc", 0.0), ["a", "b", "c"]);
    }

    #[test]
    fn characters_as_wide_as_each_other_break_the_same_line_in_the_same_places() {
        let lines = [
            "",
            " ",
            "one two three",
            "0123456789 ab  cd   ",
            "a 0123456789abc d           e",
            "permission denied for table refund, ask the owner of the schema",
            "          x",
            "éé wörds and ë… (2,000 characters)",
            "…ééééééééééééééééééé  é",
        ];
        for chars in 0..70 {
            let room = wide(chars) / TEXT;
            WIDTHS.with_borrow_mut(|widths| {
                for line in lines {
                    let one = same_width(line, widths).expect("all are as wide");
                    let same = rows_of_same(line, (room / one) as usize);
                    assert_eq!(same, rows_of(line, room, widths), "{chars}: {line}");
                }
            });
        }
        WIDTHS.with_borrow_mut(|widths| {
            for other in ["a\nb", "a\rb", "a\tb", "\u{7f}"] {
                assert_eq!(same_width(other, widths), None, "{other:?}");
            }
            // Not in a character of another font: that depends on the computer.
            let mut widths = widths.clone();
            widths['é' as usize] *= 2.0;
            assert_eq!(same_width("wé", &mut widths), None);
            assert!(same_width("we", &mut widths).is_some());
        });
    }

    #[test]
    fn a_point_in_a_row_is_a_place_in_its_line() {
        let ten = wide(10);
        let x = |chars: f32| chars * char_width('x', style::MONO) as f32 * TEXT;
        let line = "one é two three\nx";
        let rows: Vec<_> = rows_at(line, ten).collect();
        assert_eq!(rows, [(0, "one é two "), (11, "three"), (17, "x")]);
        assert_eq!(byte_at("one é", x(-3.0)), 0);
        assert_eq!(byte_at("one é", x(0.4)), 0);
        assert_eq!(byte_at("one é", x(0.6)), 1);
        assert_eq!(byte_at("one é", x(4.9)), "one é".len());
        assert_eq!(byte_at("one é", x(50.0)), "one é".len());

        let parts: Vec<_> = selected_parts(line, ten, 7..13, false).collect();
        assert_eq!(parts.len(), 2);
        assert!((parts[0].x - x(6.0)).abs() < 0.01 && parts[0].y == 0.0);
        assert!((parts[1].width - x(2.0)).abs() < 0.01 && parts[1].y == ROW_HEIGHT);
        assert_eq!(selected_parts("", ten, 0..0, true).count(), 1);
        assert_eq!(selected_parts("", ten, 0..0, false).count(), 0);
    }

    #[test]
    fn rows_are_counted_again_only_for_what_changed() {
        let ten = wide(10);
        let line = |rows: usize| vec!["x"; rows].join("\n");
        let mut counted = Counted::default();
        let mut log = vec![line(1), line(2)];
        counted.follow(&log, 2, ten);
        assert_eq!(counted.rows, [1, 2]);
        // One more, and the oldest one gone.
        log.remove(0);
        log.push(line(3));
        // This one would only be seen when it is counted again.
        log[0] = line(5);
        counted.follow(&log, 3, ten);
        assert_eq!(counted.rows, [2, 3]);
        counted.follow(&log, 3, wide(20));
        assert_eq!(counted.rows, [5, 3]);
        // All other lines.
        log = vec![line(4)];
        counted.follow(&log, 4, wide(20));
        assert_eq!(counted.rows, [4]);
        log.clear();
        counted.follow(&log, 4, wide(20));
        assert!(counted.rows.is_empty());
    }
}
