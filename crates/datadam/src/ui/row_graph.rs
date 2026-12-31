//! The drawing of a row and the rows related to it: blocks made of ordinary
//! widgets, over a canvas with only the lines. The places come from
//! [`row_graph::layout`](datadam_core::usecase::row_graph::layout()), which
//! counts what is in a block; every part here has exactly the height it counts.

use iced::widget::canvas::{self, Frame, Geometry, LineCap, Path, Program, Stroke};
use iced::widget::scrollable::{Direction, Scrollbar};
use iced::widget::text::Wrapping;
use iced::widget::{
    Stack, button, center_y, column, container, mouse_area, pin, row, rule, scrollable, stack, text,
};
use iced::{Alignment, Color, Element, Fill, Point, Rectangle, Renderer, Size, Theme, mouse};

use crate::app::{ActivePane, App, Message, RelationsMessage, RelationsTab, Spot};
use crate::ui::anim::{self, Motion};
use crate::ui::pane_click::pane_click;
use crate::ui::results::{cell_text, hover_text};
use crate::ui::scroll_at::scroll_at;
use crate::ui::style;
use crate::ui::text_width::{measure, shorten, shorten_lines, text_width, width_within};
use crate::ui::tip::Tips;
use crate::worker::TabId;
use datadam_core::domain::{Cell, ConnId, Dialect};
use datadam_core::usecase::row_graph::{
    Block, BlockId, Content, Curve, Field, FieldKind, Layout, LineState, Link, ListContent,
    MAX_BLOCKS, Part, Rect, RowContent, RowGraph, Side, Sizes, Status,
};

/// The sizes of everything in a drawing.
pub const SIZES: Sizes = Sizes {
    width: 250.0,
    header: 30.0,
    line: 22.0,
    message: 56.0,
    padding: 6.0,
    column_gap: 135.0,
    row_gap: 20.0,
    lane: 20.0,
    margin: 32.0,
};

const TEXT: f32 = style::size::SMALL;
/// Left and right in a block.
const SIDE: f32 = 8.0;
/// The most room for the name of a column, with the space behind it.
const NAME: f32 = 90.0;
const NAME_GAP: f32 = 8.0;
/// For the name of a foreign key on its line: on both sides a piece of the line
/// stays in view, with the arrow.
const KEY_NAME: f32 = SIZES.column_gap - 2.0 * 24.0;
const NAME_HEIGHT: f32 = 16.0;
/// Kept free between a block and the name of a key, for the arrow.
const BESIDE: f32 = ARROW + 4.0;
/// Lines of a message that fit in its height.
const MESSAGE_LINES: usize = 3;
const SEPARATOR: &str = " · ";
/// On a line of which the row is elsewhere in the drawing.
const MARK: &str = "↗";

pub fn block_id(tab: TabId, block: BlockId) -> iced::widget::Id {
    iced::widget::Id::from(format!("relations-{tab}-{block:?}"))
}

fn scroll_id(tab: TabId) -> iced::widget::Id {
    iced::widget::Id::from(format!("relations-{tab}"))
}

/// Between the borders and the space at the sides. The starting block has the
/// thickest border.
fn inner_width(border: f32) -> f32 {
    SIZES.width - 2.0 * border - 2.0 * SIDE
}

/// Of a block that is only a text, in whole points so that nothing is blurred.
pub fn text_height(block: &Block) -> f32 {
    let (shown, _) = message_lines(&block.message().unwrap_or_default(), inner_width(1.0));
    let text = measure(&shown, TEXT, style::SANS, inner_width(1.0));
    (text.height + 2.0 * SIZES.padding + 2.0).ceil()
}

/// As much of a message as fits, and whether that is not all.
fn message_lines(message: &str, room: f32) -> (String, bool) {
    let flat = message.split_whitespace().collect::<Vec<_>>().join(" ");
    shorten_lines(&flat, MESSAGE_LINES, room, TEXT, style::SANS)
}

pub fn view<'a>(
    app: &'a App,
    tab: TabId,
    conn: ConnId,
    relations: &'a RelationsTab,
) -> Element<'a, Message> {
    let active = app.active_pane() == ActivePane::Drawing;
    let looks = Looks {
        tab,
        tips: app.pane_tips(),
        motion: app.motion,
        names_index: app.dialect(conn) == Dialect::Postgres,
        focus: relations.current().filter(|_| active),
    };
    let canvas = relations.canvas;
    let origin = Point::new(canvas.x, canvas.y);
    let content = drawing(&looks, relations, origin);
    let moved = relations.moved;
    let scroll = scrollable(content)
        .id(scroll_id(tab))
        .direction(Direction::Both {
            vertical: Scrollbar::default(),
            horizontal: Scrollbar::default(),
        })
        .on_scroll(move |viewport| {
            let offset = viewport.absolute_offset();
            let at = Point::new(origin.x + offset.x, origin.y + offset.y);
            Message::Relations(tab, RelationsMessage::Scrolled(moved, at))
        })
        .width(Fill)
        .height(Fill);
    let view = relations.view;
    let scroll = scroll_at(
        scroll,
        scroll_id(tab),
        (tab, moved),
        Point::new(view.x - canvas.x, view.y - canvas.y),
        Size::new(view.width, view.height),
        move |size| Message::Relations(tab, RelationsMessage::Resized(size)),
    );
    let mut layers = stack![container(scroll).style(style::drawing)];
    if relations.graph.is_full() {
        let full = format!(
            "This drawing is full ({MAX_BLOCKS} blocks). Fold something in to look further."
        );
        let note = container(text(full)).padding([6, 12]).style(style::popup);
        layers = layers.push(container(note).center_x(Fill).padding(10));
    }
    let framed = container(layers)
        .padding(2)
        .style(style::active_outline(active));
    pane_click(framed, Message::PaneClicked(ActivePane::Drawing))
}

struct Looks {
    tab: TabId,
    tips: Tips,
    motion: Motion,
    /// The server makes no index for a foreign key by itself.
    names_index: bool,
    focus: Option<(BlockId, Spot)>,
}

/// The canvas with the lines, the names of the columns and the blocks. All of
/// them, in view or not: 200 blocks take about a millisecond.
fn drawing<'a>(looks: &Looks, relations: &'a RelationsTab, origin: Point) -> Element<'a, Message> {
    let graph = &relations.graph;
    let layout = &relations.layout;
    let arrows = graph.links().iter().map(|link| !link.columns.is_empty());
    let lines = canvas::Canvas::new(Lines {
        lines: layout.links.iter().copied().zip(arrows).collect(),
        origin,
    })
    .width(relations.canvas.width)
    .height(relations.canvas.height);
    let mut layers = Stack::new()
        .width(relations.canvas.width)
        .height(relations.canvas.height)
        .push(lines);
    let at = |x: f32, y: f32| Point::new(x - origin.x, y - origin.y);
    for (link, name) in graph.links().iter().zip(&relations.names) {
        if let Some(name) = name {
            let label = link_label(&looks.tips, &link.columns, name.width);
            layers = layers.push(pin(label).position(at(name.x, name.y)));
        }
    }
    for (block, rect) in graph.blocks().iter().zip(&layout.blocks) {
        let block = looks.block(block, rect);
        layers = layers.push(pin(block).position(at(rect.x, rect.y)));
    }
    layers.into()
}

/// The names of the columns of a foreign key as they are shown, and whether
/// they were cut.
fn key_name(columns: &[String]) -> (String, bool) {
    shorten(&columns.join(", "), KEY_NAME - 6.0, TEXT, style::MONO)
}

/// Where the names of the keys are: in the middle of their line, or as near to
/// it as there is a place without a block or another name.
pub fn name_places(graph: &RowGraph, layout: &Layout) -> Vec<Option<Rect>> {
    let mut places = vec![None; layout.links.len()];
    let mut taken: Vec<Rect> = Vec::new();
    let links = || graph.links().iter().zip(&layout.links).enumerate();
    // A line from a block to itself is short, but goes up and down: there is
    // still a place on it when the middle is taken.
    let own = |link: &Link| link.from.block == link.to.block;
    let ordered = links().filter(|(_, (link, _))| !own(link));
    for (i, (link, curve)) in ordered.chain(links().filter(|(_, (link, _))| own(link))) {
        if link.columns.is_empty() {
            continue;
        }
        let (shown, _) = key_name(&link.columns);
        let width = text_width(&shown, TEXT, style::MONO) + 6.0;
        let place = name_place(curve, width, &layout.blocks, &taken);
        taken.push(place);
        places[i] = Some(place);
    }
    places
}

/// The best place on a line, from its middle to its ends. The name can be a bit
/// to one side, as long as it is still on the line.
fn name_place(curve: &Curve, width: f32, blocks: &[Rect], names: &[Rect]) -> Rect {
    const STEPS: i32 = 40;
    let middle = name_rect(curve, 0.5, 0.0, width);
    let mut best = (f32::INFINITY, middle);
    for step in 0..=STEPS {
        for t in [0.5 + step as f32 / 80.0, 0.5 - step as f32 / 80.0] {
            for aside in [0.0, 0.2, -0.2, 0.4, -0.4] {
                let place = name_rect(curve, t, aside * width, width);
                let over = |others: &[Rect], around| -> f32 {
                    others.iter().map(|o| overlap(o, &place, around)).sum()
                };
                // Beside a block is an arrow, which should stay in view too.
                let cost = 10.0 * (over(blocks, 0.0) + over(names, 0.0)) + over(blocks, BESIDE);
                if cost < best.0 {
                    best = (cost, place);
                }
                if cost == 0.0 {
                    return place;
                }
            }
        }
    }
    best.1
}

/// How much of `b` is covered by `a` with some space to its left and right.
fn overlap(a: &Rect, b: &Rect, around: f32) -> f32 {
    let wide = (a.right() + around).min(b.right()) - (a.x - around).max(b.x);
    let high = a.bottom().min(b.bottom()) - a.y.max(b.y);
    wide.max(0.0) * high.max(0.0)
}

fn name_rect(curve: &Curve, t: f32, aside: f32, width: f32) -> Rect {
    let on = curve.at(t);
    Rect {
        x: (on.x + aside - width / 2.0).round(),
        y: (on.y - NAME_HEIGHT / 2.0).round(),
        width,
        height: NAME_HEIGHT,
    }
}

fn link_label<'a>(tips: &Tips, columns: &[String], width: f32) -> Element<'a, Message> {
    let names = columns.join(", ");
    let (shown, cut) = key_name(columns);
    let shown = text(shown).size(TEXT).font(style::MONO);
    let shown = shown.style(style::weak_text).wrapping(Wrapping::None);
    let label = container(shown)
        .center_x(width)
        .center_y(NAME_HEIGHT)
        .clip(true)
        .style(style::drawing);
    with_tip(tips, label, cut.then_some(names))
}

impl Looks {
    fn block<'a>(&self, block: &'a Block, rect: &Rect) -> Element<'a, Message> {
        let start = block.side == Side::Start;
        let border = if start { 2.0 } else { 1.0 };
        let room = inner_width(border);
        let empty = matches!(block.content, Content::Empty(_));
        let mut parts = column![];
        if !empty {
            parts = parts.push(self.header(block, start, border));
        }
        let names = names_width(block);
        for part in block.parts() {
            // A block that is only a text has no more height than that needs.
            let height = if empty {
                rect.height - 2.0 * border
            } else {
                SIZES.part(part)
            };
            let content = self.part(block, part, room, names);
            // Without a header the text shows that the keyboard is here.
            let spot = if empty { Spot::Block } else { Spot::Part(part) };
            let focused = self.focus == Some((block.id, spot));
            parts = parts.push(
                container(center_y(content).padding(0))
                    .height(height)
                    .width(Fill)
                    .clip(true)
                    .style(style::active_outline(focused)),
            );
        }
        let body = container(parts)
            .id(block_id(self.tab, block.id))
            .width(rect.width)
            .height(rect.height)
            .padding(border)
            .clip(true)
            .style(style::block(start));
        // A list has lines to click, the block itself does nothing.
        match block.content {
            Content::Row(_) if block.status == Status::Ready => mouse_area(body)
                .on_press(self.press(block.id, Spot::Block))
                .interaction(mouse::Interaction::Pointer)
                .into(),
            _ => body.into(),
        }
    }

    fn press(&self, block: BlockId, spot: Spot) -> Message {
        Message::Relations(self.tab, RelationsMessage::Press(block, spot))
    }

    /// The name of the table, how many rows there are and "Open table".
    fn header<'a>(&self, block: &'a Block, start: bool, border: f32) -> Element<'a, Message> {
        let mut header = row![].spacing(8).align_y(Alignment::Center);
        let mut room = inner_width(border);
        if let Content::Row(content) = &block.content
            && block.status == Status::Ready
        {
            // Whether its relations are unfolded.
            let sign = if content.open { "−" } else { "+" };
            let sign = text(sign).style(style::block_weak_text).width(9);
            header = header.push(sign.align_x(Alignment::Center));
            room -= 17.0;
        }
        let count = match &block.content {
            Content::List(list) => list.count(),
            Content::Row(_) | Content::Empty(_) => None,
        };
        if let Some(count) = &count {
            room -= text_width(count, TEXT, style::SANS) + 8.0;
        }
        // The space before it, and around it in the button.
        room -= text_width("Open table", TEXT, style::SANS) + 8.0 + 8.0;
        let size = style::size::BODY;
        let (shown, cut) = shorten(&block.label, room, size, style::BOLD);
        let name = text(shown).size(size).font(style::BOLD);
        let name = name.wrapping(Wrapping::None);
        let name = container(name).width(Fill).clip(true);
        header = header.push(with_tip(&self.tips, name, cut.then(|| block.label.clone())));
        if let Some(count) = count {
            let count = text(count).size(TEXT).style(style::block_weak_text);
            header = header.push(count.wrapping(Wrapping::None));
        }
        let open = text("Open table").size(TEXT).wrapping(Wrapping::None);
        let open = button(open)
            .padding([2, 4])
            .style(style::link)
            .on_press(self.press(block.id, Spot::OpenTable));
        let focused = self.focus == Some((block.id, Spot::OpenTable));
        header = header.push(container(open).style(style::active_outline(focused)));
        let focused = self.focus == Some((block.id, Spot::Block));
        container(
            container(header)
                .padding([0.0, SIDE])
                .center_y(Fill)
                .style(style::active_outline(focused)),
        )
        .width(Fill)
        .height(SIZES.header - border)
        .style(style::block_header(start))
        .into()
    }

    fn part<'a>(
        &self,
        block: &'a Block,
        part: Part,
        room: f32,
        names: f32,
    ) -> Element<'a, Message> {
        let action = |label: String| self.action(block.id, part, label);
        match (part, &block.content) {
            (Part::Field(i), Content::Row(row)) => match row.field(i) {
                Some(field) => self.field(block.id, part, field, room, names),
                None => text("").into(),
            },
            (Part::Line(i), Content::List(list)) => self.line(block.id, list, i, room),
            (Part::Columns, Content::Row(row)) => action(columns_label(row)),
            (Part::MoreRelations, Content::Row(row)) => {
                action(format!("Show {} more", row.more_relations))
            }
            (Part::ShowMore, _) => action("Show more".into()),
            (Part::OpenTable, _) => action("Open table to see all".into()),
            (Part::Retry, _) => action("Try again".into()),
            (Part::Spinner, _) => container(anim::spinner(14.0, self.motion))
                .center_x(Fill)
                .into(),
            (Part::Message, _) => self.message(block, room),
            (Part::Field(_) | Part::Line(_) | Part::Columns | Part::MoreRelations, _) => {
                text("").into()
            }
        }
    }

    fn action<'a>(&self, block: BlockId, part: Part, label: String) -> Element<'a, Message> {
        let label = text(label).size(TEXT).wrapping(Wrapping::None);
        button(center_y(label).padding(0))
            .width(Fill)
            .height(Fill)
            .padding([0.0, SIDE])
            .style(style::link)
            .on_press(self.press(block, Spot::Part(part)))
            .into()
    }

    /// Cut to what fits in its fixed height, with everything in the tooltip.
    fn message<'a>(&self, block: &Block, room: f32) -> Element<'a, Message> {
        let mut message = block.message().unwrap_or_default();
        if self.names_index
            && let Some(columns) = block.slow_key()
        {
            message += &format!(" Maybe {} has no index.", columns.join(", "));
        }
        let (shown, cut) = message_lines(&message, room);
        let failed = matches!(block.status, Status::Failed(_));
        let style = if failed {
            style::block_error_text
        } else {
            style::block_weak_text
        };
        let shown = text(shown).size(TEXT).style(style);
        let shown = container(shown.wrapping(Wrapping::WordOrGlyph))
            .padding([0.0, SIDE])
            .width(Fill)
            .max_height(SIZES.message)
            .clip(true);
        let full: String = message.chars().take(2000).collect();
        with_tip(&self.tips, shown, cut.then_some(full))
    }

    fn field<'a>(
        &self,
        block: BlockId,
        part: Part,
        field: Field<'a>,
        room: f32,
        names: f32,
    ) -> Element<'a, Message> {
        let name = &field.column.name;
        let font = name_font(field.kind);
        let (shown, cut) = shorten(name, names - NAME_GAP, TEXT, font);
        let label = text(shown).size(TEXT).font(font);
        let label = label.style(style::block_weak_text).wrapping(Wrapping::None);
        let label = container(label).width(names).clip(true);
        let label = with_tip(&self.tips, label, cut.then(|| name.clone()));
        let value = self.value(block, part, 0, field.cell, room - names);
        let value = container(value).width(Fill).clip(true);
        row![label, value]
            .padding([0.0, SIDE])
            .align_y(Alignment::Center)
            .into()
    }

    /// A value with its tooltip and menu.
    fn value<'a>(
        &self,
        block: BlockId,
        part: Part,
        n: usize,
        cell: &Cell,
        room: f32,
    ) -> Element<'a, Message> {
        let (shown, cut) = cell_text(cell, TEXT, style::SANS, |line, _| {
            shorten(line, room, TEXT, style::SANS)
        });
        let menu = RelationsMessage::ValueMenu(block, part, n);
        let shown = mouse_area(shown).on_right_press(Message::Relations(self.tab, menu));
        with_tip(&self.tips, shown, cut.then(|| hover_text(cell).to_string()))
    }

    /// A row of a list: its first values, as many as fit.
    fn line<'a>(
        &self,
        block: BlockId,
        list: &'a ListContent,
        i: usize,
        mut room: f32,
    ) -> Element<'a, Message> {
        let part = Part::Line(i);
        let LineState { opened, marked } = list.line_state(i);
        let width = |s: &str| text_width(s, TEXT, style::SANS);
        if marked.is_some() {
            room -= width(MARK) + 4.0;
        }
        let separator = width(SEPARATOR);
        let mut values = row![].align_y(Alignment::Center);
        for (n, (_, cell)) in list.line(i).enumerate() {
            let wanted = match cell {
                Cell::Null => text_width("NULL", TEXT, style::ITALIC),
                Cell::Text(s) => {
                    let first = s.lines().next().unwrap_or("");
                    width_within(first, room, TEXT, style::SANS)
                }
                Cell::Binary { len, .. } => width(&format!("[BLOB {len} bytes]")),
            };
            if n > 0 {
                // At least a few characters of it, or nothing.
                if room < separator + wanted.min(40.0) {
                    break;
                }
                room -= separator;
                values = values.push(text(SEPARATOR).size(TEXT).style(style::block_weak_text));
            }
            values = values.push(self.value(block, part, n, cell, room));
            room -= wanted.min(room);
        }
        let mut line = row![container(values).width(Fill).clip(true)]
            .padding([0.0, SIDE])
            .align_y(Alignment::Center);
        if marked.is_some() {
            let mark = text(MARK).size(TEXT).style(style::block_accent_text);
            line = line.push(with_tip(
                &self.tips,
                mark,
                Some("This row is in the drawing already. Click to go there".into()),
            ));
        }
        let lit = opened.is_some() || marked.is_some();
        let line = container(center_y(line).padding(0)).height(Fill);
        let line = if lit {
            line.style(style::selected_cell)
        } else {
            line
        };
        mouse_area(column![rule::horizontal(1).style(rule::weak), line])
            .on_press(self.press(block, Spot::Part(part)))
            .interaction(mouse::Interaction::Pointer)
            .into()
    }
}

fn name_font(kind: FieldKind) -> iced::Font {
    match kind {
        FieldKind::PrimaryKey => style::BOLD,
        FieldKind::ForeignKey | FieldKind::Plain => style::SANS,
    }
}

/// The room for the names of the columns of a row: what the widest needs, so
/// that the values get the rest.
fn names_width(block: &Block) -> f32 {
    let Content::Row(row) = &block.content else {
        return 0.0;
    };
    let shown = block.parts().into_iter().filter_map(|part| match part {
        Part::Field(i) => row.field(i),
        _ => None,
    });
    let widths = shown.map(|f| width_within(&f.column.name, NAME, TEXT, name_font(f.kind)));
    (widths.fold(0.0, f32::max) + NAME_GAP).min(NAME)
}

fn columns_label(row: &RowContent) -> String {
    if row.shows_all() {
        "Show fewer".into()
    } else {
        format!("Show all {} columns", row.columns())
    }
}

fn with_tip<'a>(
    tips: &Tips,
    content: impl Into<Element<'a, Message>>,
    full: Option<String>,
) -> Element<'a, Message> {
    match full {
        Some(full) => tips.value(content, full),
        None => content.into(),
    }
}

/// The lines between the blocks, with an arrowhead where there is a relation.
struct Lines {
    lines: Vec<(Curve, bool)>,
    origin: Point,
}

const ARROW: f32 = 8.0;

impl Program<Message> for Lines {
    type State = ();

    fn draw(
        &self,
        _state: &(),
        renderer: &Renderer,
        theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        let color = style::relation(theme);
        for (curve, arrow) in &self.lines {
            self.draw_line(&mut frame, curve, *arrow, color);
        }
        vec![frame.into_geometry()]
    }
}

impl Lines {
    fn draw_line(&self, frame: &mut Frame, curve: &Curve, arrow: bool, color: Color) {
        let point = |p: datadam_core::usecase::row_graph::Point| {
            Point::new(p.x - self.origin.x, p.y - self.origin.y)
        };
        let tip = point(curve.to);
        // The curve arrives level, from the side of its last control point.
        let back = if curve.control[1].x < curve.to.x {
            -ARROW
        } else {
            ARROW
        };
        let end = if arrow {
            Point::new(tip.x + back * 0.8, tip.y)
        } else {
            tip
        };
        let path = Path::new(|b| {
            b.move_to(point(curve.from));
            b.bezier_curve_to(point(curve.control[0]), point(curve.control[1]), end);
        });
        let stroke = Stroke::default().with_color(color).with_width(1.6);
        frame.stroke(&path, stroke.with_line_cap(LineCap::Round));
        if arrow {
            let head = Path::new(|b| {
                b.move_to(tip);
                b.line_to(Point::new(tip.x + back, tip.y - ARROW / 2.0));
                b.line_to(Point::new(tip.x + back, tip.y + ARROW / 2.0));
                b.close();
            });
            frame.fill(&head, color);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::text_width::LOOKED_UP;
    use datadam_core::domain::{
        ColumnMeta, ForeignKey, IncomingKey, ReferringRows, TableRelations,
    };
    use datadam_core::usecase::row_graph::{Answer, RowGraph, Wanted};

    /// An order with 50 lines on the screen, all with values this long.
    fn graph(length: usize) -> RowGraph {
        let columns = |names: [&str; 3]| -> Vec<ColumnMeta> {
            let column = |name: &str| ColumnMeta {
                name: name.into(),
                type_name: "TEXT".into(),
                origin: None,
            };
            names.map(column).into()
        };
        let long = || Cell::Text("wide ".repeat(length / 5));
        let id = |i: usize| Cell::Text(i.to_string());
        let order = vec![id(1), long(), long()];
        let names = columns(["id", "note", "address"]);
        let mut graph = RowGraph::open("shop".into(), "orders".into(), names, order.clone());
        let key = ForeignKey {
            name: "fk".into(),
            table: "order_line".into(),
            columns: vec!["order_id".into()],
            ref_database: "shop".into(),
            ref_table: "orders".into(),
            ref_columns: vec!["id".into()],
        };
        loop {
            let lookups = graph.next_lookups();
            if lookups.is_empty() {
                break;
            }
            for lookup in lookups {
                let answer = match &lookup.wanted {
                    Wanted::Relations { table, .. } => Answer::Relations(Ok(TableRelations {
                        primary_key: vec!["id".into()],
                        outgoing: vec![],
                        incoming: if table == "orders" {
                            vec![IncomingKey {
                                database: "shop".into(),
                                key: key.clone(),
                            }]
                        } else {
                            vec![]
                        },
                    })),
                    Wanted::Row { .. } => {
                        let names = columns(["id", "note", "address"]);
                        Answer::Row(Ok(Some((names, order.clone()))))
                    }
                    Wanted::Referring { .. } => Answer::Referring(Ok(ReferringRows {
                        columns: columns(["id", "order_id", "product"]),
                        rows: (0..50).map(|i| vec![id(i), id(1), long()]).collect(),
                        truncated: false,
                    })),
                };
                graph.answer(lookup.id, answer);
            }
        }
        let list = graph.blocks()[1].id;
        for _ in 0..9 {
            graph.show_more(list);
        }
        graph
    }

    /// Drawn again on every frame, so a long value may not cost more than one
    /// that is just too wide.
    #[test]
    fn only_what_fits_of_a_long_value_is_measured() {
        let looked_up = |length| {
            let graph = graph(length);
            let lines = |b: &Block| b.parts().len();
            assert_eq!(graph.blocks().iter().map(lines).max(), Some(50));
            let looks = Looks {
                tab: 1,
                tips: Tips::default(),
                motion: Motion::new(false),
                names_index: false,
                focus: None,
            };
            let before = LOOKED_UP.get();
            for block in graph.blocks() {
                looks.block(block, &Rect::default());
            }
            LOOKED_UP.get() - before
        };
        let short = looked_up(200);
        assert!(short > 50 * 20, "{short}");
        assert_eq!(looked_up(10_000), short);
    }
}
