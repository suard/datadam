//! Result grid for query results. Only the rows and columns in view are built, so
//! large results stay fast.

use std::ops::Range;

use iced::widget::scrollable::{Direction, Scrollbar};
use iced::widget::text::Wrapping;
use iced::widget::{column, container, mouse_area, row, scrollable, text, tooltip};
use iced::{Alignment, Element, Fill, Font, Length, Padding, Size, font, mouse};

use crate::app::{Action, GridScroll, Menu, Message, grid_body_id, grid_header_id};
use crate::ui::anim::Motion;
use crate::ui::frozen::frozen;
use crate::ui::in_view::{self, Item};
use crate::ui::navigator::tip;
use crate::ui::sort_icon::{busy_icon, sort_button};
use crate::ui::style;
use crate::ui::text_width::{text_width, width_within};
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
        let mut msg = format!("{} row(s) affected", rs.affected_rows);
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
/// part of the first line that is shown.
pub(crate) fn cell_text<'a>(
    cell: &Cell,
    size: f32,
    font: Font,
    shorten: impl FnOnce(&str) -> (String, bool),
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
            let (mut shown, mut cut) = shorten(first);
            if !cut && first.len() < s.len() {
                // There is more, mostly on other lines.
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
    let shorten = |line: &str| match line.char_indices().nth(MAX_INLINE_CHARS) {
        Some((end, _)) => (format!("{}…", &line[..end]), true),
        None => (line.to_string(), false),
    };
    let (content, cut) = cell_text(cell, TEXT_SIZE, font, shorten);
    let linked = linked && matches!(cell, Cell::Text(_));
    let hidden = match cell {
        Cell::Text(s) => cut || !fits(s, width, font, linked),
        Cell::Null | Cell::Binary { .. } => cut,
    };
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

/// Whether all of a value on one line can be seen in a cell of this width.
fn fits(value: &str, width: f32, font: Font, linked: bool) -> bool {
    let mut room = width - 2.0 * CELL_PADDING;
    if linked {
        room -= LINK_GAP + text_width(LINK, TEXT_SIZE, style::SANS);
    }
    width_within(value, room, TEXT_SIZE, font) <= room
}
