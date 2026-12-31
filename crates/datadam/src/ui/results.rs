//! Result grid for query results. Only the rows and columns in view are built, so
//! large results stay fast.

use std::ops::Range;

use iced::widget::scrollable::{Direction, Scrollbar};
use iced::widget::text::Wrapping;
use iced::widget::{column, container, mouse_area, row, scrollable, text, tooltip};
use iced::{Alignment, Element, Fill, Font, Length, Padding, Size, font, mouse};

use crate::app::{Action, GridScroll, Menu, Message, grid_body_id, grid_header_id};
use crate::ui::anim::Motion;
use crate::ui::format::count;
use crate::ui::frozen::frozen;
use crate::ui::in_view::{self, Item};
use crate::ui::navigator::tip;
use crate::ui::sort_icon::{busy_icon, sort_button};
use crate::ui::style;
use crate::ui::text_width::{char_width, text_width};
use crate::worker::TabId;
use datadam_core::domain::export::Block;
use datadam_core::domain::fk::ColumnLink;
use datadam_core::domain::{Cell, ColumnMeta, ResultSet, Sort};

pub(crate) const ROW_HEIGHT: f32 = 24.0;
/// Room kept free for the vertical scrollbar.
const SCROLLBAR_ROOM: f32 = 14.0;
pub(crate) const NUMBER_WIDTH: f32 = 52.0;
const TEXT_SIZE: f32 = style::size::BODY;
const CHAR_WIDTH: f32 = 8.0;
/// Every character of [`style::MONO`] is 0.6 of its size wide.
const MONO_CHAR_WIDTH: f32 = 0.6 * TEXT_SIZE;
const MIN_COL_WIDTH: f32 = 60.0;
/// Left of a column name.
const NAME_PADDING: f32 = 6.0;
/// Between a column name and its sort button, which is a square.
const SORT_BUTTON_GAP: f32 = 4.0;
const MAX_COL_WIDTH: f32 = 360.0;
/// Rows drawn above and below the visible area, so fast scrolling looks smooth.
const OVERSCAN: usize = 10;
/// The same for the columns at each side of it.
const OVERSCAN_COLUMNS: usize = 2;
const MAX_INLINE_CHARS: usize = 200;
/// How much wider the characters of a text can be on their own than together,
/// where they move closer, as in "To".
const NARROWEST: f64 = 1.3;
/// The same for those of an arrow, which is one sign in the font of the grid: "<=>".
const NARROWEST_ARROW: f64 = 1.6;
/// Widths are not more exact than this.
const SLACK: f64 = 1.0;
/// No more of a value is read to find its first line: it can be megabytes long.
const READ: usize = 4_096;
/// Left and right of what is in a cell.
const CELL_PADDING: f32 = 6.0;
/// Shows the row that a foreign key value refers to.
const LINK: &str = "↗";
/// Between a value and its [`LINK`].
const LINK_GAP: f32 = 4.0;

/// Where the columns of a result are, and at which side their values. The same
/// in every frame, so it is kept with the result.
#[derive(Debug, Default)]
pub struct Columns {
    /// Where each ends, from the start of the first one.
    ends: Vec<f32>,
    /// Numbers at the right, so that their digits line up; the rest at the left.
    sides: Vec<Alignment>,
}

impl Columns {
    /// Widths estimated from the header and the first rows, for a grid in `font`.
    pub(crate) fn new(rs: &ResultSet, font: Font) -> Self {
        let char_width = if font == style::MONO {
            MONO_CHAR_WIDTH
        } else {
            CHAR_WIDTH
        };
        let widths = rs.columns.iter().enumerate().map(|(i, col)| {
            let widest = rs.rows.widest().get(i).copied().unwrap_or(0);
            let widest = widest.max(col.name.chars().count()) as f32 * char_width;
            (widest + 2.0 + NAME_PADDING + SORT_BUTTON_GAP + ROW_HEIGHT)
                .clamp(MIN_COL_WIDTH, MAX_COL_WIDTH)
        });
        let ends = widths.scan(0.0, |end, width| {
            *end += width;
            Some(*end)
        });
        Self {
            ends: ends.collect(),
            sides: rs.columns.iter().map(side).collect(),
        }
    }

    /// Where a column starts and ends, from the start of the first one.
    pub(crate) fn place(&self, column: usize) -> (f32, f32) {
        let start = column
            .checked_sub(1)
            .map_or(0.0, |before| self.ends[before]);
        (start, self.ends[column])
    }

    fn width(&self) -> f32 {
        self.ends.last().copied().unwrap_or(0.0)
    }

    /// The columns to build for a view of `room` wide that starts at `x`.
    fn in_view(&self, x: f32, room: f32) -> Range<usize> {
        let first = self.ends.partition_point(|end| *end <= x);
        // The one that goes on past the edge too.
        let last = self.ends.partition_point(|end| *end < x + room) + 1;
        first.saturating_sub(OVERSCAN_COLUMNS)..(last + OVERSCAN_COLUMNS).min(self.ends.len())
    }

    /// These columns next to each other, each in its own place.
    fn row<'a>(
        &self,
        shown: Range<usize>,
        cell: impl Fn(usize, f32, Alignment) -> Element<'a, Message>,
    ) -> Element<'a, Message> {
        let items = shown.map(|column| {
            let (start, end) = self.place(column);
            Item {
                key: column as u64,
                at: start,
                content: cell(column, end - start, self.sides[column]),
            }
        });
        in_view::columns(self.width(), items)
    }
}

#[allow(clippy::too_many_arguments)]
pub fn result_grid<'a>(
    tab: TabId,
    rs: &'a ResultSet,
    columns: &Columns,
    scroll: GridScroll,
    sort: Option<Sort>,
    // Given when the rows have not followed `sort` for a while.
    sorting: Option<Motion>,
    editable: bool,
    selection: Option<Block>,
    links: &[Option<ColumnLink>],
    font: Font,
    available: Size,
) -> Element<'a, Message> {
    if !rs.has_rows() {
        let mut msg = format!("{} affected", count(rs.affected_rows, "row"));
        if let Some(id) = rs.last_insert_id {
            msg.push_str(&format!(" — last insert id: {id}"));
        }
        return container(text(msg)).padding([8, 0]).into();
    }

    // Header and stripes reach the right edge, even when the columns don't.
    // The last column can be scrolled clear of the vertical scrollbar.
    let cells_width =
        (columns.width() + SCROLLBAR_ROOM).max(available.width - SCROLLBAR_ROOM - NUMBER_WIDTH);
    // The row numbers cover the left of the view. The scrollable does not tell a
    // new place when everything fits, after the window got larger or rows were
    // deleted, so the end is looked at here too.
    let beside_numbers = (available.width - NUMBER_WIDTH).max(0.0);
    let x = scroll.x.min((cells_width - beside_numbers).max(0.0));
    let in_view = columns.in_view(x, beside_numbers);

    // The monospaced font comes without a bold one.
    let name_font = if font == style::MONO {
        font
    } else {
        style::BOLD
    };
    let sign = text("#").size(TEXT_SIZE).font(font).style(style::weak_text);
    let sign = container(grid_cell(sign.into(), NUMBER_WIDTH, Alignment::Center))
        .style(style::grid_header);
    let header = columns.row(in_view.clone(), |i, w, side| {
        let col = &rs.columns[i];
        let dir = sort.filter(|s| s.column == i).map(|s| s.descending);
        let next = match dir {
            None => "ascending",
            Some(false) => "descending",
            Some(true) => "off",
        };
        let label = row![
            // A long name ends before the button.
            container(
                text(&col.name)
                    .size(TEXT_SIZE)
                    .font(name_font)
                    .wrapping(Wrapping::None),
            )
            .width(Fill)
            .align_x(side)
            .clip(true),
            match sorting.filter(|_| dir.is_some()) {
                Some(motion) => busy_icon(ROW_HEIGHT, motion),
                None => sort_button(dir, ROW_HEIGHT, Message::SortColumn(tab, i)),
            },
        ]
        .spacing(SORT_BUTTON_GAP)
        .align_y(Alignment::Center);
        let cell = container(label)
            .width(w)
            .height(ROW_HEIGHT)
            .padding(Padding::ZERO.left(NAME_PADDING))
            .clip(true);
        tooltip(
            mouse_area(cell)
                .on_press(Message::SortColumn(tab, i))
                .interaction(mouse::Interaction::Pointer),
            tip(format!(
                "{}\n{}\nClick to sort {next}",
                col.name, col.type_name
            )),
            tooltip::Position::Bottom,
        )
        .into()
    });
    let header = container(header)
        .style(style::grid_header)
        .height(ROW_HEIGHT)
        .width(cells_width);
    let header = scrollable(frozen(sign, header))
        .id(grid_header_id(tab))
        .direction(Direction::Horizontal(Scrollbar::hidden()))
        .on_scroll(move |viewport| Message::GridHeaderScrolled(tab, viewport.absolute_offset().x))
        .width(Fill);

    let total = rs.rows.len();
    let viewport = (available.height - ROW_HEIGHT).max(0.0);
    let y = scroll
        .y
        .min((total as f32 * ROW_HEIGHT - viewport).max(0.0));
    let first = ((y / ROW_HEIGHT) as usize)
        .saturating_sub(OVERSCAN)
        .min(total);
    let last = (first + (viewport / ROW_HEIGHT) as usize + 2 * OVERSCAN).min(total);

    let mut numbers = Vec::with_capacity(last - first);
    let mut body = Vec::with_capacity(last - first);
    let shown = (first..last).filter_map(|idx| Some((idx, rs.rows.row(idx)?)));
    for (idx, cells) in shown {
        let number = mouse_area(grid_cell(
            text((idx + 1).to_string())
                .size(TEXT_SIZE)
                .font(font)
                .style(style::weak_text)
                .into(),
            NUMBER_WIDTH,
            Alignment::Center,
        ))
        .on_press(Message::RowPress { tab, row: idx })
        .interaction(mouse::Interaction::Pointer);
        let line = columns.row(
            in_view.start..in_view.end.min(cells.len()),
            |col, w, side| {
                let selected = selection.as_ref().is_some_and(|b| b.contains(idx, col));
                let linked = links.get(col).is_some_and(Option::is_some);
                cell_view(
                    tab,
                    idx,
                    col,
                    &cells[col],
                    w,
                    side,
                    font,
                    editable,
                    selected,
                    linked,
                )
            },
        );
        let number = container(number);
        let line = container(line).width(cells_width).height(ROW_HEIGHT);
        let (number, line) = if idx % 2 == 1 {
            (number.style(style::stripe), line.style(style::stripe))
        } else {
            (number, line)
        };
        let item = |content| Item {
            key: idx as u64,
            at: idx as f32 * ROW_HEIGHT,
            content,
        };
        numbers.push(item(number.into()));
        body.push(item(line.into()));
    }
    let height = total as f32 * ROW_HEIGHT;
    let numbers = container(in_view::lines(height, numbers))
        .width(NUMBER_WIDTH)
        .style(style::grid_numbers);
    let body = frozen(
        numbers,
        container(in_view::lines(height, body)).width(cells_width),
    );

    let body = scrollable(body)
        .id(grid_body_id(tab))
        .direction(Direction::Both {
            vertical: Scrollbar::default(),
            horizontal: Scrollbar::default(),
        })
        .on_scroll(move |viewport| Message::GridScrolled(tab, viewport))
        .width(Fill)
        .height(Fill);

    column![header, body].into()
}

fn side(column: &ColumnMeta) -> Alignment {
    if column.is_numeric() {
        Alignment::End
    } else {
        Alignment::Start
    }
}

/// Content that does not fit starts at the left on every `side`.
fn grid_cell(content: Element<'_, Message>, width: f32, side: Alignment) -> Element<'_, Message> {
    container(content)
        .align_x(side)
        .width(Length::Fixed(width))
        .height(ROW_HEIGHT)
        .padding([3.0, CELL_PADDING])
        .clip(true)
        .into()
}

/// A value on one line, and whether there is more to it. `shorten` gives the
/// part of the first line that is shown. It hears whether more follows that line:
/// if it says that nothing is cut off, a "…" comes after the line for that.
pub(crate) fn cell_text<'a>(
    cell: &Cell,
    size: f32,
    font: Font,
    shorten: impl FnOnce(&str, bool) -> (String, bool),
) -> (Element<'a, Message>, bool) {
    match cell {
        Cell::Null => {
            let italic = Font {
                style: font::Style::Italic,
                ..font
            };
            let null = text("NULL").size(size).font(italic);
            (null.style(style::weak_text).into(), false)
        }
        Cell::Text(s) => {
            let first = up_to(s, READ).lines().next().unwrap_or("");
            // Mostly on other lines.
            let follows = first.len() < s.len();
            let (mut shown, mut cut) = shorten(first, follows);
            if !cut && follows {
                shown.push('…');
                cut = true;
            }
            let shown = text(shown).size(size).font(font);
            (shown.wrapping(Wrapping::None).into(), cut)
        }
        Cell::Binary { len, .. } => {
            let blob = text(format!("[BLOB {len} bytes]")).size(size).font(font);
            let blob = blob.style(style::weak_text).wrapping(Wrapping::None);
            (blob.into(), true)
        }
    }
}

/// All of a value (or a good part of a very long one), for its tooltip.
pub(crate) fn hover_text(cell: &Cell) -> &str {
    match cell {
        Cell::Null => "",
        Cell::Text(s) => {
            let mut rest = s.chars();
            rest.nth(2000 - 1);
            &s[..s.len() - rest.as_str().len()]
        }
        Cell::Binary { preview, .. } => preview,
    }
}

/// The start of a text, of at most so many bytes.
fn up_to(s: &str, bytes: usize) -> &str {
    &s[..s.floor_char_boundary(bytes)]
}

#[allow(clippy::too_many_arguments)]
fn cell_view(
    tab: TabId,
    row: usize,
    col: usize,
    cell: &Cell,
    width: f32,
    side: Alignment,
    font: Font,
    editable: bool,
    selected: bool,
    linked: bool,
) -> Element<'_, Message> {
    let linked = linked && matches!(cell, Cell::Text(_));
    let mut room = width - 2.0 * CELL_PADDING;
    if linked {
        room -= LINK_GAP + text_width(LINK, TEXT_SIZE, style::SANS);
    }
    // Beside a link nothing is drawn past the room.
    let edge = if linked { room } else { room + CELL_PADDING };
    let (content, hidden) = cell_text(cell, TEXT_SIZE, font, |line, follows| {
        if follows && ends_before(line, edge, font) {
            return (format!("{line}…"), true);
        }
        let (shown, more) = in_cell(line, room, font);
        (shown, more || follows)
    });
    let hover = hidden.then(|| hover_text(cell));
    let content = if linked {
        row![
            container(content).width(Fill).align_x(side).clip(true),
            mouse_area(text(LINK).size(TEXT_SIZE).style(style::accent_text))
                .on_press(Message::PeekCell { tab, row, col })
                .interaction(mouse::Interaction::Pointer),
        ]
        .spacing(LINK_GAP)
        .into()
    } else {
        content
    };
    let content = grid_cell(content, width, side);
    let content: Element<'_, Message> = if selected {
        container(content).style(style::selected_cell).into()
    } else {
        content
    };
    let mut cell = mouse_area(content)
        .on_press(Message::CellPress { tab, row, col })
        .on_enter(Message::CellEnter { tab, row, col })
        .on_right_press(Message::ShowMenu(Menu::Cell { tab, row, col }));
    if editable {
        cell = cell.on_double_click(Message::Do(Action::EditRow(tab, row)));
    }
    match hover {
        Some(full) => tooltip(cell, tip(full), tooltip::Position::FollowCursor).into(),
        None => cell.into(),
    }
}

/// Whether the end of a line can be seen in a cell with this edge. A "…" must come
/// after it then, if there are more lines, or the value looks complete. Every
/// frame asks this of every cell, so nothing is laid out for it.
fn ends_before(line: &str, edge: f32, font: Font) -> bool {
    if line.chars().nth(MAX_INLINE_CHARS).is_some() {
        return false;
    }
    let ascii = line.is_ascii();
    let mut width = 0.0;
    for c in line.chars() {
        if c == '\r' || !c.is_ascii() && Script::of(c).is_none() {
            // The end can be anywhere, such as at the left. All of the line is laid
            // out (see `unseen`), so a "…" costs nothing.
            return true;
        }
        // How wide a tab is depends on where it is.
        if !c.is_control() {
            width += least(c, char_width(c, font), ascii);
        }
    }
    width * f64::from(TEXT_SIZE) <= f64::from(edge) + SLACK
}

/// The least room that a character of this width takes in a line. When all of the
/// line is ASCII iced leaves out the kerning (see `unseen`), and it is as wide as its
/// characters.
fn least(c: char, width: f64, ascii: bool) -> f64 {
    match c {
        _ if ascii => width,
        '<' | '=' | '>' => width / NARROWEST_ARROW,
        _ => width / NARROWEST,
    }
}

/// What a cell with this much room shows of a line, and whether there is more to
/// it than can be seen. A character past the edge takes as long to lay out as one
/// before it, so of those only a few are there.
fn in_cell(line: &str, room: f32, font: Font) -> (String, bool) {
    let (line, long) = match line.char_indices().nth(MAX_INLINE_CHARS) {
        Some((end, _)) => (&line[..end], true),
        None => (line, false),
    };
    // Up to the edge of the cell, for a text that is as narrow as can be.
    let enough = f64::from((room + CELL_PADDING) / TEXT_SIZE + 1.0);
    let ascii = line.is_ascii() && !long;
    let (mut width, mut least_width) = (0.0, 0.0);
    let mut end = line.len();
    for (i, c) in line.char_indices() {
        if least_width > enough {
            end = i;
            break;
        }
        let one = char_width(c, font);
        width += one;
        least_width += least(c, one, ascii);
    }
    let more = long || (width * f64::from(TEXT_SIZE)) as f32 > room;
    let (seen, rest) = line.split_at(end);
    let mut shown = match unseen(seen, rest, long) {
        Some(far) if end < line.len() => return (format!("{seen}{far}"), more),
        _ => line.to_string(),
    };
    if long {
        shown.push('…');
    }
    (shown, more)
}

/// What must stay of the `rest` of a line, though it is not seen. iced puts a line
/// at the height that suits all fonts in it, so one character of each script that
/// is only there. And it does without ligatures and kerning when all of a text is
/// ASCII, so one character that is not. None when what is seen can depend on more.
fn unseen(seen: &str, rest: &str, long: bool) -> Option<String> {
    let plain = |s: &str| s.bytes().all(|b| (b' '..=b'~').contains(&b));
    if plain(seen) && plain(rest) {
        // Mostly.
        return Some(if long { "…".into() } else { String::new() });
    }
    let mut scripts = Vec::new();
    for c in seen.chars() {
        let script = Script::of(c)?;
        if !scripts.contains(&script) {
            scripts.push(script);
        }
    }
    let mut far = String::new();
    let mut ascii = seen.is_ascii();
    for c in rest.chars().chain(long.then_some('…')) {
        let script = Script::of(c)?;
        let new = !scripts.contains(&script);
        if new && script == Script::Mark {
            return None;
        }
        if new {
            scripts.push(script);
        }
        if new || ascii && !c.is_ascii() {
            far.push(c);
            ascii &= c.is_ascii();
        }
    }
    Some(far)
}

/// Characters that come from the same font, go from left to right, and take about
/// the room that each has on its own.
#[derive(Clone, Copy, PartialEq)]
enum Script {
    /// Those in the font of the grid.
    Plain,
    /// On top of the character before it.
    Mark,
    Kana,
    Han,
    Hangul,
    Emoji,
}

impl Script {
    fn of(c: char) -> Option<Self> {
        Some(match c {
            ' '..='~' | '¡'..='¬' | '®'..='ſ' => Self::Plain,
            'Α'..='Ρ' | 'Σ'..='Ω' | 'α'..='ω' | 'Ѐ'..='џ' => Self::Plain,
            '–' | '—' | '‘'..='„' | '•' | '…' | '€' => Self::Plain,
            '\u{300}'..='\u{36f}' => Self::Mark,
            '、' | '。' | 'ぁ'..='ゖ' | 'ァ'..='ー' => Self::Kana,
            '一'..='\u{9fff}' => Self::Han,
            '가'..='힣' => Self::Hangul,
            // Without the colours of a skin, which change the one before it.
            '\u{1f300}'..='\u{1f3fa}' | '\u{1f400}'..='\u{1f64f}' => Self::Emoji,
            _ => return None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::text_width::tests::fonts;
    use crate::ui::text_width::{LAID_OUT, measure};

    fn cell(line: &str) -> (String, bool) {
        fonts();
        in_cell(line, 348.0, style::SANS)
    }

    #[test]
    fn a_line_that_fits_is_all_there() {
        for line in ["", "a value", "日本語", "e\u{301}"] {
            assert_eq!(cell(line), (line.to_string(), false));
        }
    }

    #[test]
    fn past_the_edge_only_what_changes_the_rest_stays() {
        let start = |line: &str, end: &str| {
            let (shown, more) = cell(line);
            let start = shown.strip_suffix(end).expect("this at the end");
            assert!(more && line.starts_with(start), "{shown}");
            assert!(start.chars().count() < 100, "{shown}");
        };
        start(&"x".repeat(150), "x");
        // Longer than a cell ever shows.
        start(&"x".repeat(1_000), "x…");
        start(&"日".repeat(1_000), "日…");
        start(&format!("{}日本é", "x".repeat(150)), "x日");
        start(&format!("{}éé日", "x".repeat(150)), "xé日");
    }

    /// Wider than the cell by their characters, but not in it.
    #[test]
    fn the_end_of_a_line_that_is_not_as_wide_as_its_characters_counts_as_seen() {
        fonts();
        for part in [
            "a\t",
            "xxxxxxxxxxxxxxxxxxxx\r",
            "🇳🇱",
            "👩\u{200d}👧",
            "שלום ",
        ] {
            let line = part.repeat(80 / part.chars().count());
            let wide = text_width(&line, TEXT_SIZE, style::SANS);
            assert!(ends_before(&line, wide / 1.8, style::SANS), "{part:?}");
        }
    }

    /// Every frame asks this of every cell in view, and new ones scroll in.
    #[test]
    fn nothing_is_laid_out_to_know_where_a_line_ends() {
        fonts();
        let signs = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789+/=_(){};. éü";
        let signs: Vec<char> = signs.chars().collect();
        for font in [style::SANS, style::MONO] {
            // To draw the characters asks for these too.
            for c in &signs {
                char_width(*c, font);
            }
            let before = LAID_OUT.get();
            let mut ends = [0; 2];
            for i in 0..300 {
                // Other pairs in each.
                let line = (0..30 + i % 50).map(|n| signs[(i * 7 + n * (i + 1)) % signs.len()]);
                let line: String = line.collect();
                ends[usize::from(ends_before(&line, 354.0, font))] += 1;
            }
            assert_eq!(LAID_OUT.get(), before);
            assert!(ends.iter().all(|n| *n > 30), "{ends:?}");
        }
    }

    /// In the font of the grid an arrow is a sign of its own.
    #[test]
    fn a_line_of_arrows_is_there_up_to_the_edge() {
        fonts();
        for font in [style::SANS, style::MONO] {
            for part in ["<==>", "==>", "<=> ", "-->", "=>", "<--> ==> "] {
                let (shown, more) = in_cell(&format!("é{}", part.repeat(45)), 348.0, font);
                let wide = measure(&shown, TEXT_SIZE, font, f32::INFINITY).width;
                assert!(more && wide >= 354.0, "{part}: {wide}");
            }
        }
    }

    /// From right to left, or one sign of more than one character.
    #[test]
    fn a_line_that_depends_on_what_is_far_away_stays_whole() {
        for end in ["שלום", "👩\u{200d}👧", "🇳🇱", "e\u{301}", "\t"] {
            let line = format!("{}{end}", "x".repeat(150));
            assert_eq!(cell(&line), (line.clone(), true));
        }
    }
}
