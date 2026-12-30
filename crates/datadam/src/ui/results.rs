//! Result grid for query results. Only the rows in view are built, so large
//! results stay fast.

use iced::widget::scrollable::{Direction, Scrollbar};
use iced::widget::text::Wrapping;
use iced::widget::{Column, column, container, mouse_area, row, scrollable, space, text, tooltip};
use iced::{Element, Fill, Font, Length, font, mouse};

use crate::app::{Action, GridScroll, Menu, Message, Sort, grid_body_id, grid_header_id};
use crate::ui::navigator::tip;
use crate::ui::sort_icon::{self, sort_icon};
use crate::ui::style;
use crate::ui::text_width::{text_width, width_within};
use crate::worker::TabId;
use datadam_core::domain::export::Block;
use datadam_core::domain::fk::ColumnLink;
use datadam_core::domain::{Cell, ResultSet};

pub(crate) const ROW_HEIGHT: f32 = 24.0;
/// Room kept free for the vertical scrollbar.
const SCROLLBAR_ROOM: f32 = 14.0;
pub(crate) const NUMBER_WIDTH: f32 = 52.0;
const TEXT_SIZE: f32 = style::size::BODY;
const CHAR_WIDTH: f32 = 8.0;
/// Every character of [`style::MONO`] is 0.6 of its size wide.
const MONO_CHAR_WIDTH: f32 = 0.6 * TEXT_SIZE;
const MIN_COL_WIDTH: f32 = 60.0;
/// Between a column name and its sort icon.
const SORT_ICON_GAP: f32 = 4.0;
const MAX_COL_WIDTH: f32 = 360.0;
/// Rows drawn above and below the visible area, so fast scrolling looks smooth.
const OVERSCAN: usize = 10;
const MAX_INLINE_CHARS: usize = 200;
/// Left and right of what is in a cell.
const CELL_PADDING: f32 = 6.0;
/// Shows the row that a foreign key value refers to.
const LINK: &str = "↗";
/// Between a value and its [`LINK`].
const LINK_GAP: f32 = 4.0;

#[allow(clippy::too_many_arguments)]
pub fn result_grid<'a>(
    tab: TabId,
    rs: &'a ResultSet,
    scroll: GridScroll,
    sort: Option<Sort>,
    editable: bool,
    selection: Option<Block>,
    links: &[Option<ColumnLink>],
    font: Font,
    available: f32,
) -> Element<'a, Message> {
    if !rs.has_rows() {
        let mut msg = format!("{} row(s) affected", rs.affected_rows);
        if let Some(id) = rs.last_insert_id {
            msg.push_str(&format!(" — last insert id: {id}"));
        }
        return container(text(msg)).padding([8, 0]).into();
    }

    let widths = column_widths(rs, font);
    // Header and stripes reach the right edge, even when the columns don't.
    let total_width = (NUMBER_WIDTH + widths.iter().sum::<f32>()).max(available - SCROLLBAR_ROOM);

    let header = row(std::iter::once(grid_cell(
        text("#").size(TEXT_SIZE).style(style::weak_text).into(),
        NUMBER_WIDTH,
    ))
    .chain(
        rs.columns
            .iter()
            .zip(&widths)
            .enumerate()
            .map(|(i, (col, &w))| {
                let dir = sort.filter(|s| s.column == i).map(|s| s.descending);
                let next = match dir {
                    None => "ascending",
                    Some(false) => "descending",
                    Some(true) => "off",
                };
                let label = row![
                    // A long name ends before the icon.
                    container(
                        text(&col.name)
                            .size(TEXT_SIZE)
                            .font(style::BOLD)
                            .wrapping(Wrapping::None),
                    )
                    .width(Fill)
                    .clip(true),
                    sort_icon(dir),
                ]
                .spacing(SORT_ICON_GAP);
                tooltip(
                    mouse_area(grid_cell(label.into(), w))
                        .on_press(Message::SortColumn(tab, i))
                        .interaction(mouse::Interaction::Pointer),
                    tip(format!(
                        "{}\n{}\nClick to sort {next}",
                        col.name, col.type_name
                    )),
                    tooltip::Position::Bottom,
                )
                .into()
            }),
    ));
    let header = scrollable(
        container(header)
            .style(style::grid_header)
            .width(total_width),
    )
    .id(grid_header_id(tab))
    .direction(Direction::Horizontal(Scrollbar::hidden()))
    .on_scroll(move |viewport| Message::GridHeaderScrolled(tab, viewport.absolute_offset().x))
    .width(Fill);

    // Virtual scrolling: spacers stand in for the rows outside the viewport.
    let total = rs.rows.len();
    let viewport = if scroll.height > 0.0 {
        scroll.height
    } else {
        1000.0
    };
    let first = ((scroll.y / ROW_HEIGHT) as usize)
        .saturating_sub(OVERSCAN)
        .min(total);
    let last = (first + (viewport / ROW_HEIGHT) as usize + 2 * OVERSCAN).min(total);

    let mut body = Column::new()
        .width(total_width)
        .push(space().height(first as f32 * ROW_HEIGHT));
    for (idx, cells) in rs.rows[first..last].iter().enumerate() {
        let idx = first + idx;
        let number = mouse_area(grid_cell(
            text((idx + 1).to_string())
                .size(TEXT_SIZE)
                .font(font)
                .style(style::weak_text)
                .into(),
            NUMBER_WIDTH,
        ))
        .on_press(Message::RowPress { tab, row: idx })
        .interaction(mouse::Interaction::Pointer);
        let line =
            row(
                std::iter::once(number.into()).chain(cells.iter().zip(&widths).enumerate().map(
                    |(col, (cell, &w))| {
                        let selected = selection.as_ref().is_some_and(|b| b.contains(idx, col));
                        let linked = links.get(col).is_some_and(Option::is_some);
                        cell_view(tab, idx, col, cell, w, font, editable, selected, linked)
                    },
                )),
            );
        let line = container(line).width(total_width);
        body = body.push(if idx % 2 == 1 {
            line.style(style::stripe)
        } else {
            line
        });
    }
    body = body.push(space().height((total - last) as f32 * ROW_HEIGHT));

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

fn grid_cell(content: Element<'_, Message>, width: f32) -> Element<'_, Message> {
    container(content)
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
            let first = s.lines().next().unwrap_or("");
            let (mut shown, mut cut) = shorten(first);
            if !cut && first.len() < s.len() {
                // There are more lines.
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
pub(crate) fn hover_text(cell: &Cell) -> String {
    match cell {
        Cell::Null => String::new(),
        Cell::Text(s) => s.chars().take(2000).collect(),
        Cell::Binary { preview, .. } => preview.clone(),
    }
}

#[allow(clippy::too_many_arguments)]
fn cell_view(
    tab: TabId,
    row: usize,
    col: usize,
    cell: &Cell,
    width: f32,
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
            container(content).width(Fill).clip(true),
            mouse_area(text(LINK).size(TEXT_SIZE).style(style::accent_text))
                .on_press(Message::PeekCell { tab, row, col })
                .interaction(mouse::Interaction::Pointer),
        ]
        .spacing(LINK_GAP)
        .into()
    } else {
        content
    };
    let content = grid_cell(content, width);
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

/// Column widths estimated from the header and the first rows, which are in
/// `font`.
pub(crate) fn column_widths(rs: &ResultSet, font: Font) -> Vec<f32> {
    let char_width = if font == style::MONO {
        MONO_CHAR_WIDTH
    } else {
        CHAR_WIDTH
    };
    rs.columns
        .iter()
        .enumerate()
        .map(|(i, col)| {
            let widest = rs
                .rows
                .iter()
                .take(200)
                .filter_map(|r| r.get(i))
                .map(|c| match c {
                    Cell::Null => 4,
                    Cell::Text(s) => s.lines().next().unwrap_or("").chars().take(60).count(),
                    Cell::Binary { .. } => 18,
                })
                .max()
                .unwrap_or(0);
            let name = col.name.chars().count() as f32 * CHAR_WIDTH;
            let widest = (widest as f32 * char_width).max(name);
            (widest + 14.0 + SORT_ICON_GAP + sort_icon::WIDTH).clamp(MIN_COL_WIDTH, MAX_COL_WIDTH)
        })
        .collect()
}

fn tsv_escape(s: &str) -> String {
    s.replace(['\t', '\n', '\r'], " ")
}

pub fn row_to_tsv(row: &[Cell]) -> String {
    row.iter()
        .map(|c| tsv_escape(&c.to_clipboard()))
        .collect::<Vec<_>>()
        .join("\t")
}
