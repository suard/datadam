//! The drawing of a row and the rows related to it: blocks made of ordinary
//! widgets, over a canvas with only the lines. The places come from
//! [`row_graph::layout`](datadam_core::usecase::row_graph::layout()), which
//! counts what is in a block; every part here has exactly the height it counts.

use iced::widget::canvas::{self, Frame, Geometry, LineCap, Path, Program, Stroke};
use iced::widget::scrollable::{Direction, Scrollbar};
use iced::widget::text::Wrapping;
use iced::widget::{
    Stack, button, center_y, column, container, mouse_area, pin, row, rule, scrollable, stack,
    text, tooltip,
};
use iced::{Alignment, Color, Element, Fill, Point, Rectangle, Renderer, Size, Theme, mouse};

use crate::app::{ActivePane, App, Message, RelationsMessage, RelationsTab, Spot};
use crate::ui::anim::{self, Motion};
use crate::ui::navigator::tip;
use crate::ui::pane_click::pane_click;
use crate::ui::results::{cell_text, hover_text};
use crate::ui::scroll_at::scroll_at;
use crate::ui::style;
use crate::worker::TabId;
use datadam_core::domain::{Cell, ConnId, Dialect};
use datadam_core::usecase::row_graph::{
    Block, BlockId, Content, Curve, Field, FieldKind, LineState, ListContent, MAX_BLOCKS, Part,
    Rect, RowContent, Side, Sizes, Status,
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
    margin: 32.0,
};

const TEXT: f32 = style::size::SMALL;
/// Left and right in a block.
const SIDE: f32 = 8.0;
/// Room for the name of a column.
const NAME: f32 = 90.0;
/// A character of the code typeface, as a part of its size.
const MONO_CHAR: f32 = 0.6;
/// How much wider a bold text is.
const BOLDER: f32 = 1.08;
const SEPARATOR: &str = " · ";

pub fn block_id(tab: TabId, block: BlockId) -> iced::widget::Id {
    iced::widget::Id::from(format!("relations-{tab}-{block:?}"))
}

fn scroll_id(tab: TabId) -> iced::widget::Id {
    iced::widget::Id::from(format!("relations-{tab}"))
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
        motion: app.motion,
        names_index: app.dialect(conn) == Dialect::Postgres,
        focus: relations.current().filter(|_| active),
    };
    let canvas = relations.canvas;
    let origin = Point::new(canvas.x, canvas.y);
    let content = drawing(&looks, relations, origin);
    let scroll = scrollable(content)
        .id(scroll_id(tab))
        .direction(Direction::Both {
            vertical: Scrollbar::default(),
            horizontal: Scrollbar::default(),
        })
        .on_scroll(move |viewport| {
            let offset = viewport.absolute_offset();
            let at = Point::new(origin.x + offset.x, origin.y + offset.y);
            Message::Relations(tab, RelationsMessage::Scrolled(at))
        })
        .width(Fill)
        .height(Fill);
    let view = relations.view;
    let scroll = scroll_at(
        scroll,
        scroll_id(tab),
        (tab, relations.moved),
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
    for (link, curve) in graph.links().iter().zip(&layout.links) {
        if link.columns.is_empty() {
            continue;
        }
        let (label, width) = link_label(&link.columns);
        let x = (curve.middle.x - width / 2.0).round();
        let y = (curve.middle.y - 8.0).round();
        layers = layers.push(pin(label).position(at(x, y)));
    }
    for (block, rect) in graph.blocks().iter().zip(&layout.blocks) {
        let block = looks.block(block, rect);
        layers = layers.push(pin(block).position(at(rect.x, rect.y)));
    }
    layers.into()
}

/// The names of the columns of a foreign key, and how wide that is.
fn link_label<'a>(columns: &[String]) -> (Element<'a, Message>, f32) {
    let names = columns.join(", ");
    let room = ((SIZES.column_gap - 12.0) / (MONO_CHAR * TEXT)) as usize;
    let cut = names.chars().count() > room;
    let shown = if cut {
        names.chars().take(room - 1).chain(['…']).collect()
    } else {
        names.clone()
    };
    let width = shown.chars().count() as f32 * MONO_CHAR * TEXT + 6.0;
    let shown = text(shown).size(TEXT).font(style::MONO);
    let shown = shown.style(style::weak_text).wrapping(Wrapping::None);
    let label = container(shown)
        .center_x(width)
        .center_y(16)
        .clip(true)
        .style(style::drawing);
    let label = if cut {
        tooltip(label, tip(names), tooltip::Position::FollowCursor).into()
    } else {
        label.into()
    };
    (label, width)
}

impl Looks {
    fn block<'a>(&self, block: &'a Block, rect: &Rect) -> Element<'a, Message> {
        let start = block.side == Side::Start;
        let border = if start { 2.0 } else { 1.0 };
        let mut parts = column![self.header(block, start, border)];
        for part in block.parts() {
            let height = SIZES.part(part);
            let content = self.part(block, part);
            let focused = self.focus == Some((block.id, Spot::Part(part)));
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
        let mut room = SIZES.width - 2.0 * SIDE;
        if let Content::Row(content) = &block.content
            && block.status == Status::Ready
        {
            // Whether its relations are unfolded.
            let sign = if content.open { "−" } else { "+" };
            let sign = text(sign).style(style::weak_text).width(9);
            header = header.push(sign.align_x(Alignment::Center));
            room -= 17.0;
        }
        let count = match &block.content {
            Content::List(list) => list.count(),
            Content::Row(_) | Content::Empty(_) => None,
        };
        if let Some(count) = &count {
            room -= text_width(count, TEXT) + 8.0;
        }
        let empty = matches!(block.content, Content::Empty(_));
        if !empty {
            room -= text_width("Open table", TEXT) + 8.0 + 8.0;
        }
        let size = style::size::BODY;
        let shown = shorten(&block.label, room / BOLDER, size);
        let cut = shown.len() < block.label.len();
        let shown = if cut { shown + "…" } else { shown };
        let mut name = text(shown).size(size).wrapping(Wrapping::None);
        name = if empty {
            name.style(style::weak_text)
        } else {
            name.font(style::BOLD)
        };
        let name = container(name).width(Fill).clip(true);
        header = header.push(with_tip(name, cut.then(|| block.label.clone())));
        if let Some(count) = count {
            let count = text(count).size(TEXT).style(style::weak_text);
            header = header.push(count.wrapping(Wrapping::None));
        }
        if !empty {
            let open = text("Open table").size(TEXT).wrapping(Wrapping::None);
            let open = button(open)
                .padding([2, 4])
                .style(style::link)
                .on_press(self.press(block.id, Spot::OpenTable));
            let focused = self.focus == Some((block.id, Spot::OpenTable));
            header = header.push(container(open).style(style::active_outline(focused)));
        }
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

    fn part<'a>(&self, block: &'a Block, part: Part) -> Element<'a, Message> {
        let action = |label: String| self.action(block.id, part, label);
        match (part, &block.content) {
            (Part::Field(i), Content::Row(row)) => match row.field(i) {
                Some(field) => self.field(block.id, part, field),
                None => text("").into(),
            },
            (Part::Line(i), Content::List(list)) => self.line(block.id, list, i),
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
            (Part::Message, _) => self.message(block),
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
    fn message<'a>(&self, block: &Block) -> Element<'a, Message> {
        let mut message = block.message().unwrap_or_default();
        if self.names_index
            && let Some(columns) = block.slow_key()
        {
            message += &format!(" Maybe {} has no index.", columns.join(", "));
        }
        let line = SIZES.width - 2.0 * SIDE - 4.0;
        // Three lines, that lose a word at the end when they wrap.
        let flat = message.split_whitespace().collect::<Vec<_>>().join(" ");
        let shown = shorten(&flat, 2.6 * line, TEXT);
        let cut = shown.len() < flat.len();
        let shown = if cut { shown + "…" } else { shown };
        let failed = matches!(block.status, Status::Failed(_));
        let style = if failed {
            style::error_text
        } else {
            style::weak_text
        };
        let shown = text(shown).size(TEXT).style(style);
        let shown = container(shown.wrapping(Wrapping::WordOrGlyph))
            .padding([0.0, SIDE])
            .width(Fill)
            .max_height(SIZES.message)
            .clip(true);
        let full: String = message.chars().take(2000).collect();
        with_tip(shown, cut.then_some(full))
    }

    fn field<'a>(&self, block: BlockId, part: Part, field: Field<'a>) -> Element<'a, Message> {
        let name = &field.column.name;
        let shown = shorten(name, NAME - 6.0, TEXT);
        let cut = shown.len() < name.len();
        let shown = if cut { shown + "…" } else { shown };
        let mut label = text(shown).size(TEXT).wrapping(Wrapping::None);
        label = match field.kind {
            FieldKind::PrimaryKey => label.font(style::BOLD).style(style::weak_text),
            FieldKind::ForeignKey | FieldKind::Plain => label.style(style::weak_text),
        };
        let label = container(label).width(NAME).clip(true);
        let label = with_tip(label, cut.then(|| name.clone()));
        let room = SIZES.width - NAME - 2.0 * SIDE - 4.0;
        let value = self.value(block, part, 0, field.cell, room);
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
        let (shown, cut) = cell_text(cell, TEXT, |line| shorten(line, room, TEXT));
        let menu = RelationsMessage::ValueMenu(block, part, n);
        let shown = mouse_area(shown).on_right_press(Message::Relations(self.tab, menu));
        with_tip(shown, cut.then(|| hover_text(cell)))
    }

    /// A row of a list: its first values, as many as fit.
    fn line<'a>(&self, block: BlockId, list: &'a ListContent, i: usize) -> Element<'a, Message> {
        let part = Part::Line(i);
        let LineState { opened, marked } = list.line_state(i);
        let mut room = SIZES.width - 2.0 * SIDE - 4.0;
        if marked.is_some() {
            room -= 18.0;
        }
        let separator = text_width(SEPARATOR, TEXT);
        let mut values = row![].align_y(Alignment::Center);
        for (n, (_, cell)) in list.line(i).enumerate() {
            let wanted = match cell {
                Cell::Null => text_width("NULL", TEXT),
                Cell::Text(s) => text_width(s.lines().next().unwrap_or(""), TEXT),
                Cell::Binary { .. } => text_width("[BLOB 00000 bytes]", TEXT),
            };
            if n > 0 {
                // At least a few characters of it, or nothing.
                if room < separator + wanted.min(40.0) {
                    break;
                }
                room -= separator;
                values = values.push(text(SEPARATOR).size(TEXT).style(style::weak_text));
            }
            values = values.push(self.value(block, part, n, cell, room));
            room -= wanted.min(room);
        }
        let mut line = row![container(values).width(Fill).clip(true)]
            .padding([0.0, SIDE])
            .align_y(Alignment::Center);
        if marked.is_some() {
            let mark = text("↗").size(TEXT).style(style::accent_text);
            line = line.push(with_tip(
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

fn columns_label(row: &RowContent) -> String {
    if row.shows_all() {
        "Show fewer".into()
    } else {
        format!("Show all {} columns", row.columns())
    }
}

fn with_tip<'a>(
    content: impl Into<Element<'a, Message>>,
    full: Option<String>,
) -> Element<'a, Message> {
    match full {
        Some(full) => tooltip(content, tip(full), tooltip::Position::FollowCursor).into(),
        None => content.into(),
    }
}

/// About how wide a text is on one line. A guess, as this is asked for every
/// value on every frame; what is a little too wide is clipped.
fn text_width(s: &str, size: f32) -> f32 {
    s.chars().map(char_width).sum::<f32>() * size
}

fn char_width(c: char) -> f32 {
    match c {
        ' ' | '.' | ',' | ':' | ';' | '\'' | '|' | '!' | 'i' | 'l' | 'j' | 'I' | '·' => 0.3,
        'f' | 't' | 'r' | '(' | ')' | '[' | ']' | '/' | '\\' => 0.4,
        '"' | '-' | '_' | '{' | '}' => 0.47,
        'm' | 'w' | 'M' => 0.9,
        'W' | '@' | '%' => 1.02,
        'A'..='Z' => 0.76,
        '0'..='9' => 0.63,
        c if c < '\u{2000}' => 0.62,
        _ => 1.0,
    }
}

/// As much of `s` as fits in `room`, with room left for an "…" when that is not
/// all of it.
fn shorten(s: &str, room: f32, size: f32) -> String {
    let mut left = room / size;
    let mut fits = 0;
    let mut with_dots = 0;
    for (at, c) in s.char_indices() {
        left -= char_width(c);
        if left < 0.0 {
            return s[..with_dots].to_string();
        }
        fits = at + c.len_utf8();
        if left >= 1.0 {
            with_dots = fits;
        }
    }
    s[..fits].to_string()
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

    /// How wide a text really is.
    fn measured(s: &str, size: f32, font: iced::Font) -> f32 {
        use iced::advanced::text::{self, Paragraph};
        drop(iced_test::Simulator::<()>::with_size(
            style::settings(),
            Size::new(1.0, 1.0),
            "",
        ));
        let paragraph = iced::advanced::graphics::text::Paragraph::with_text(text::Text {
            content: s,
            bounds: Size::INFINITE,
            size: size.into(),
            line_height: text::LineHeight::default(),
            font,
            align_x: text::Alignment::Default,
            align_y: iced::alignment::Vertical::Top,
            shaping: text::Shaping::Advanced,
            wrapping: Wrapping::None,
        });
        paragraph.min_bounds().width
    }

    #[test]
    fn the_guessed_width_is_close_and_not_too_small() {
        let texts = [
            "Open table",
            "2026-12-02 09:39:00",
            "grace.hopper@navy.example",
            "50+ rows",
            "billing_address_id",
            "UNITED STATES OF AMERICA",
            "WWWWWWWWWW",
            "Café Zürich, 1e étage",
            "日本語のテキスト",
        ];
        for s in texts {
            let (guess, real) = (text_width(s, 12.0), measured(s, 12.0, style::SANS));
            assert!(guess >= real - 1.0, "{s}: {guess} for {real}");
            assert!(guess <= real * 1.3, "{s}: {guess} for {real}");
            let bold = measured(s, 12.0, style::BOLD);
            assert!(guess * BOLDER >= bold - 1.0, "{s}: {guess} for {bold}");
        }
        let mono = measured("customer_id", 12.0, style::MONO);
        assert!((mono - 11.0 * MONO_CHAR * 12.0).abs() < 0.5, "{mono}");
    }

    #[test]
    fn a_text_that_fits_is_not_cut() {
        assert_eq!(shorten("status", 100.0, 12.0), "status");
        assert_eq!(shorten("", 100.0, 12.0), "");
    }

    #[test]
    fn a_cut_text_leaves_room_for_the_dots() {
        for text in [
            "billing_address_identifier",
            "WWWWWWWWWWWW",
            "日本語日本語日本語",
        ] {
            let shown = shorten(text, 90.0, 12.0);
            assert!(!shown.is_empty() && shown.len() < text.len());
            assert!(text_width(&shown, 12.0) + 12.0 <= 90.0, "{shown}");
        }
    }
}
