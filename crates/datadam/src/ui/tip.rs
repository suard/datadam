//! Tooltips: when they come and go, where they are and how they look.

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use iced::advanced::widget::{Operation, Tree, tree};
use iced::advanced::{Clipboard, Layout, Shell, Widget};
use iced::advanced::{layout, mouse, overlay, renderer};
use iced::widget::{column, container, row, text};
use iced::{
    Alignment, Element, Event, Font, Length, Point, Rectangle, Size, Vector, keyboard, window,
};

use crate::ui::style;
use crate::ui::text_width::{SHAPED, shorten, shorten_lines, text_width, wrapped};
use crate::ui::widgets::Pointer;

const DELAY: Duration = Duration::from_millis(500);
/// This soon after another one was left, the next comes at once.
const WARM: Duration = Duration::from_millis(300);
const FADE: Duration = Duration::from_millis(100);
/// Between the widget and its tooltip.
const GAP: f32 = 6.0;
/// Between the tooltip and the edge of the window.
const MARGIN: f32 = 8.0;
const HINT_WIDTH: f32 = 360.0;
const VALUE_WIDTH: f32 = 480.0;
const LINES: usize = 10;
/// So that there is always room for what is below it.
const TITLE_LINES: usize = 6;
const PADDING: [f32; 2] = [6.0, 10.0];
/// Between the first line and the detail.
const DETAIL_GAP: f32 = 10.0;
const TEXT: f32 = style::size::SMALL;

/// On which side of its widget a tooltip goes when there is room.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Above,
    Below,
    Left,
    Right,
}

/// What a tooltip says.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tip {
    title: Option<String>,
    detail: Option<String>,
    text: String,
}

impl Tip {
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            ..Self::default()
        }
    }

    /// The first line is the title.
    pub fn titled(text: &str) -> Self {
        match text.split_once('\n') {
            Some((title, rest)) => Self::new(rest).title(title),
            None => Self::new("").title(text),
        }
    }

    pub fn title(mut self, title: impl Into<String>) -> Self {
        self.title = Some(title.into());
        self
    }

    /// Something short at the end of the first line, such as a shortcut.
    pub fn detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(detail.into());
        self
    }
}

/// What all tooltips share.
#[derive(Clone, Debug)]
pub struct Tips {
    /// How long the mouse is on a widget before its tooltip comes.
    pub delay: Duration,
    fades: bool,
    blocked: bool,
    left: Rc<Cell<Left>>,
    pointer: Pointer,
}

/// When the mouse last left a widget with an open tooltip.
#[derive(Clone, Copy, Debug, Default)]
enum Left {
    #[default]
    Never,
    /// Since the last frame. Only a frame tells the time.
    Now,
    At(Instant),
}

impl Default for Tips {
    fn default() -> Self {
        Self {
            delay: DELAY,
            fades: false,
            blocked: false,
            left: Rc::default(),
            pointer: Pointer::default(),
        }
    }
}

impl Tips {
    /// None comes while a button of this mouse is down.
    pub fn with(mut self, pointer: &Pointer) -> Self {
        self.pointer = pointer.clone();
        self
    }

    pub fn fading(mut self, fades: bool) -> Self {
        self.fades = fades;
        self
    }

    /// Shows none, as something else is on top.
    pub fn blocked(mut self, blocked: bool) -> Self {
        self.blocked = blocked;
        self
    }

    /// `content`, with something to say about it.
    pub fn hint<'a, Message: 'a>(
        &self,
        content: impl Into<Element<'a, Message>>,
        tip: Tip,
        side: Side,
    ) -> Element<'a, Message> {
        self.tipped(content.into(), tip, side, false)
    }

    /// `content`, which shows only a part of `value`. There are many of these
    /// next to each other, so it comes only when the mouse rests on one.
    pub fn value<'a, Message: 'a>(
        &self,
        content: impl Into<Element<'a, Message>>,
        value: impl Into<String>,
    ) -> Element<'a, Message> {
        self.tipped(content.into(), Tip::new(value), Side::Below, true)
    }

    fn tipped<'a, Message: 'a>(
        &self,
        content: Element<'a, Message>,
        tip: Tip,
        side: Side,
        value: bool,
    ) -> Element<'a, Message> {
        Element::new(Tipped {
            content,
            tip,
            side,
            value,
            tips: self.clone(),
        })
    }

    fn is_warm(&self, now: Instant) -> bool {
        match self.left.get() {
            Left::At(at) => now.saturating_duration_since(at) < WARM,
            Left::Never | Left::Now => false,
        }
    }
}

/// The corner of a tooltip of this size, for a widget that is in view at
/// `anchor` and the mouse at `at`. It starts where the widget does, or is at the
/// mouse next to a widget that is wider.
fn place(anchor: Rectangle, at: Point, size: Size, window: Size, side: Side) -> Point {
    let right = anchor.x + anchor.width;
    let bottom = anchor.y + anchor.height;
    // What is left when it is on this side; less than nothing without room.
    let left_over = |side| match side {
        Side::Above => anchor.y - GAP - size.height - MARGIN,
        Side::Below => window.height - MARGIN - bottom - GAP - size.height,
        Side::Left => anchor.x - GAP - size.width - MARGIN,
        Side::Right => window.width - MARGIN - right - GAP - size.width,
    };
    let sides = match side {
        Side::Above => [Side::Above, Side::Below, Side::Right, Side::Left],
        Side::Below => [Side::Below, Side::Above, Side::Right, Side::Left],
        Side::Left => [Side::Left, Side::Right, Side::Below, Side::Above],
        Side::Right => [Side::Right, Side::Left, Side::Below, Side::Above],
    };
    let most = |a: &Side, b: &Side| left_over(*a).total_cmp(&left_over(*b));
    let side = sides[..2]
        .iter()
        .copied()
        .find(|side| left_over(*side) >= 0.0)
        .or_else(|| sides.into_iter().max_by(most))
        .unwrap_or(side);

    let wide = anchor.width > size.width;
    let along = if wide {
        (at.x - size.width / 2.0).clamp(anchor.x, right - size.width)
    } else {
        anchor.x
    };
    let middle = anchor.center_y() - size.height / 2.0;
    let (x, y) = match side {
        Side::Above => (along, anchor.y - GAP - size.height),
        Side::Below => (along, bottom + GAP),
        Side::Left => (anchor.x - GAP - size.width, middle),
        Side::Right => (right + GAP, middle),
    };
    // The start is in view when not all of it can be.
    let inside = |at: f32, size: f32, window: f32| at.min(window - MARGIN - size).max(MARGIN);
    Point::new(
        inside(x, size.width, window.width),
        inside(y, size.height, window.height),
    )
}

/// As much of `s` as fits in this many lines, and how many it takes.
fn fit(s: &str, lines: usize, room: f32, font: Font) -> (String, usize) {
    // A text breaks its lines at these too.
    let s = s.replace("\r\n", "\n").replace('\r', "\n");
    let mut shown = String::new();
    let mut used = 0;
    let mut rest = s.lines().peekable();
    while let Some(line) = rest.next() {
        let left = lines - used;
        let (mut part, mut cut) = shorten_lines(line, left, room, TEXT, font);
        let mut takes = wrapped(&part, room, TEXT, font).max(1);
        if takes >= left && !cut && rest.peek().is_some() {
            // The last line that fits, but not the last there is.
            part = shorten_lines(&format!("{line}…"), left, room, TEXT, font).0;
            takes = left;
            cut = true;
        }
        if used > 0 {
            shown.push('\n');
        }
        shown.push_str(&part);
        used += takes;
        if cut || used >= lines {
            break;
        }
    }
    (shown, used)
}

impl Tip {
    /// Everything it says in at most [`LINES`] lines, faded by `alpha`.
    fn view<'a, Message: 'a>(&self, value: bool, alpha: f32) -> Element<'a, Message> {
        let width = if value { VALUE_WIDTH } else { HINT_WIDTH };
        let room = width - 2.0 * PADDING[1];
        let say = |s: String, font| {
            text(s)
                .size(TEXT)
                .font(font)
                .wrapping(text::Wrapping::WordOrGlyph)
        };
        // The detail keeps its place on the first line, whatever that is.
        let detail = self.detail.as_deref().map(|detail| {
            let (detail, _) = shorten(detail, room / 2.0, TEXT, style::SANS);
            let wide = text_width(&detail, TEXT, style::SANS) * SHAPED + DETAIL_GAP;
            let detail = say(detail, style::SANS)
                .wrapping(text::Wrapping::None)
                .style(move |theme| style::faded(style::weak_text(theme), alpha));
            (detail, wide)
        });
        let (detail, first_room) = match detail {
            Some((detail, wide)) => (Some(detail), room - wide),
            None => (None, room),
        };
        let first = |s: String, font| container(say(s, font)).max_width(first_room);

        let (title, used) = match &self.title {
            Some(title) => {
                let (title, used) = fit(title, TITLE_LINES, first_room, style::BOLD);
                (Some(first(title, style::BOLD)), used)
            }
            None => (None, 0),
        };
        let left = LINES.saturating_sub(used);
        let (top, below) = match title {
            Some(title) => {
                let body = (left > 0 && !self.text.is_empty())
                    .then(|| say(fit(&self.text, left, room, style::SANS).0, style::SANS));
                (title, body)
            }
            None => {
                let (body, _) = fit(&self.text, LINES, first_room, style::SANS);
                (first(body, style::SANS), None)
            }
        };
        let top = row![top].push(detail).spacing(DETAIL_GAP);
        let content = column![top.align_y(Alignment::Start)].push(below);
        container(content.spacing(2))
            .padding(PADDING)
            .max_width(width)
            .style(style::tip(alpha))
            .into()
    }
}

struct Tipped<'a, Message> {
    content: Element<'a, Message>,
    tip: Tip,
    side: Side,
    value: bool,
    tips: Tips,
}

#[derive(Default)]
struct State {
    phase: Phase,
    /// The value that the phase is about.
    about: String,
    /// The part of the widget that is in view, from the last event: what an
    /// overlay hears about that is not in the coordinates of the layout.
    seen: Rectangle,
    /// Of the tooltip itself: it is made anew each time.
    tip: Option<Tree>,
}

/// The mouse is at `at`, in the coordinates of the layout. Times are those of
/// frames, so there is none until the first one.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Phase {
    /// The mouse is somewhere else.
    #[default]
    Away,
    Waiting {
        since: Option<Instant>,
        at: Point,
    },
    Open {
        since: Option<Instant>,
        at: Point,
        /// How far (0 to 1) it has faded in.
        shown: f32,
    },
    /// Not again before the mouse has left.
    Closed,
}

impl<Message> Tipped<'_, Message> {
    /// What comes after `phase` with the mouse at `over`, when it is on the
    /// widget at all. In a frame, `now` is its time.
    fn next(&self, phase: Phase, over: Option<Point>, now: Option<Instant>) -> Phase {
        let Some(over) = over else {
            return Phase::Away;
        };
        if self.tips.blocked {
            return Phase::Closed;
        }
        let open = |since| Phase::Open {
            since,
            at: over,
            shown: if self.tips.fades { 0.0 } else { 1.0 },
        };
        match phase {
            Phase::Closed => Phase::Closed,
            // It may be selecting or dragging. No wait until that is over.
            Phase::Away | Phase::Waiting { .. } if self.tips.pointer.is_held() => Phase::Away,
            Phase::Away | Phase::Waiting { .. } if self.tips.delay.is_zero() => open(now),
            Phase::Away => match now {
                Some(now) if !self.value && self.tips.is_warm(now) => open(Some(now)),
                since => Phase::Waiting { since, at: over },
            },
            Phase::Waiting { at, .. } if self.value && at != over => Phase::Waiting {
                since: now,
                at: over,
            },
            Phase::Waiting { since, .. } => match (since, now) {
                (None, Some(now)) if !self.value && self.tips.is_warm(now) => open(Some(now)),
                (Some(since), Some(now))
                    if now.saturating_duration_since(since) >= self.tips.delay =>
                {
                    open(Some(now))
                }
                (since, now) => Phase::Waiting {
                    since: since.or(now),
                    at: over,
                },
            },
            Phase::Open { since, at, shown } => {
                let since = since.or(now);
                let shown = match (since, now) {
                    (Some(since), Some(now)) if self.tips.fades => {
                        let passed = now.saturating_duration_since(since);
                        (passed.as_secs_f32() / FADE.as_secs_f32()).min(1.0)
                    }
                    _ => shown,
                };
                Phase::Open { since, at, shown }
            }
        }
    }
}

/// Whether this closes a tooltip while the mouse stays on its widget.
fn closes(event: &Event) -> bool {
    matches!(
        event,
        Event::Mouse(mouse::Event::ButtonPressed(_) | mouse::Event::WheelScrolled { .. })
            | Event::Keyboard(keyboard::Event::KeyPressed { .. })
            | Event::Window(window::Event::Unfocused)
    )
}

impl<Message> Widget<Message, iced::Theme, iced::Renderer> for Tipped<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        let state = tree.state.downcast_mut::<State>();
        // Another row can take this place under the mouse, after a scroll.
        if self.value && state.phase != Phase::Away && state.about != self.tip.text {
            state.phase = Phase::Away;
        }
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn size_hint(&self) -> Size<Length> {
        self.content.as_widget().size_hint()
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.content
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn Operation,
    ) {
        self.content
            .as_widget_mut()
            .operate(&mut tree.children[0], layout, renderer, operation);
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        let now = match event {
            Event::Window(window::Event::RedrawRequested(now)) => Some(*now),
            _ => None,
        };
        if let (Some(now), Left::Now) = (now, self.tips.left.get()) {
            self.tips.left.set(Left::At(now));
        }
        let closes = closes(event);
        if now.is_some() || closes || matches!(event, Event::Mouse(_)) {
            let state = tree.state.downcast_mut::<State>();
            let seen = layout.bounds().intersection(viewport);
            let over = seen.and_then(|seen| cursor.position_over(seen));
            let next = if closes && over.is_some() {
                Phase::Closed
            } else {
                self.next(state.phase, over, now)
            };
            let was_open = matches!(state.phase, Phase::Open { .. });
            let open = matches!(next, Phase::Open { .. });
            if was_open && next == Phase::Away {
                self.tips.left.set(Left::Now);
            }
            if self.value && state.phase == Phase::Away && next != Phase::Away {
                state.about.clone_from(&self.tip.text);
            }
            state.phase = next;
            let seen = seen.unwrap_or_default();
            let moved = seen != std::mem::replace(&mut state.seen, seen);
            if was_open != open || (open && moved) {
                shell.invalidate_layout();
                shell.request_redraw();
            }
            match next {
                // The next frame tells the time.
                Phase::Waiting { since: None, .. } => shell.request_redraw(),
                Phase::Waiting {
                    since: Some(since), ..
                } => shell.request_redraw_at(since + self.tips.delay),
                Phase::Open { shown, .. } if shown < 1.0 => shell.request_redraw(),
                _ => {}
            }
        }
        self.content.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        self.content.as_widget().mouse_interaction(
            &tree.children[0],
            layout,
            cursor,
            viewport,
            renderer,
        )
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        theme: &iced::Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        self.content.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout,
            cursor,
            viewport,
        );
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &iced::Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, iced::Theme, iced::Renderer>> {
        let state = tree.state.downcast_mut::<State>();
        let tip = match state.phase {
            Phase::Open { at, shown, .. } if !self.tips.blocked => {
                let content = self.tip.view(self.value, shown);
                let tree = state.tip.get_or_insert_with(Tree::empty);
                tree.diff(&content);
                Some(overlay::Element::new(Box::new(Open {
                    content,
                    tree,
                    anchor: state.seen + translation,
                    at: at + translation,
                    side: self.side,
                })))
            }
            _ => None,
        };
        let content = self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            layout,
            renderer,
            viewport,
            translation,
        );
        match (content, tip) {
            (Some(content), Some(tip)) => {
                Some(overlay::Group::with_children(vec![content, tip]).overlay())
            }
            (content, tip) => content.or(tip),
        }
    }
}

/// The tooltip itself. The mouse goes through it.
struct Open<'b, Message> {
    content: Element<'b, Message>,
    tree: &'b mut Tree,
    anchor: Rectangle,
    at: Point,
    side: Side,
}

impl<Message> overlay::Overlay<Message, iced::Theme, iced::Renderer> for Open<'_, Message> {
    fn layout(&mut self, renderer: &iced::Renderer, window: Size) -> layout::Node {
        let limits =
            layout::Limits::new(Size::ZERO, window).shrink(Size::new(2.0 * MARGIN, 2.0 * MARGIN));
        let node = self
            .content
            .as_widget_mut()
            .layout(self.tree, renderer, &limits);
        let size = node.size();
        node.move_to(place(self.anchor, self.at, size, window, self.side))
    }

    fn operate(
        &mut self,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn Operation,
    ) {
        self.content
            .as_widget_mut()
            .operate(self.tree, layout, renderer, operation);
    }

    fn draw(
        &self,
        renderer: &mut iced::Renderer,
        theme: &iced::Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
    ) {
        self.content.as_widget().draw(
            self.tree,
            renderer,
            theme,
            style,
            layout,
            cursor,
            &layout.bounds(),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::Side::*;
    use super::*;

    const WINDOW: Size = Size::new(800.0, 500.0);
    const TIP: Size = Size::new(200.0, 60.0);

    fn button_at(x: f32, y: f32) -> Rectangle {
        Rectangle::new(Point::new(x, y), Size::new(80.0, 24.0))
    }

    fn placed(anchor: Rectangle, side: Side) -> Rectangle {
        let at = place(anchor, anchor.center(), TIP, WINDOW, side);
        Rectangle::new(at, TIP)
    }

    fn position(anchor: Rectangle, side: Side) -> (f32, f32) {
        let tip = placed(anchor, side);
        (tip.x, tip.y)
    }

    #[test]
    fn with_room_it_is_on_the_side_that_was_asked_for() {
        let button = button_at(300.0, 200.0);
        assert_eq!(position(button, Below), (300.0, 230.0));
        assert_eq!(position(button, Above), (300.0, 134.0));
        assert_eq!(position(button, Right), (386.0, 182.0));
        assert_eq!(position(button, Left), (94.0, 182.0));
    }

    #[test]
    fn without_room_it_is_on_the_other_side() {
        assert_eq!(position(button_at(300.0, 440.0), Below).1, 374.0);
        assert_eq!(position(button_at(300.0, 40.0), Above).1, 70.0);
        assert_eq!(position(button_at(600.0, 200.0), Right).0, 394.0);
        assert_eq!(position(button_at(100.0, 200.0), Left).0, 186.0);
    }

    #[test]
    fn it_stays_in_the_window_and_never_covers_its_widget() {
        let inside = Rectangle::with_size(WINDOW).shrink(MARGIN);
        for x in [0.0, 5.0, 350.0, 715.0, 720.0] {
            for y in [0.0, 5.0, 240.0, 470.0, 476.0] {
                for side in [Above, Below, Left, Right] {
                    let button = button_at(x, y);
                    let tip = placed(button, side);
                    assert!(tip.is_within(&inside), "{side:?} of {button:?}: {tip:?}");
                    assert_eq!(tip.intersection(&button), None, "{side:?} of {button:?}");
                }
            }
        }
    }

    #[test]
    fn next_to_a_wide_widget_it_is_at_the_mouse() {
        let bar = Rectangle::new(Point::new(190.0, 80.0), Size::new(600.0, 28.0));
        let x = |at: f32| place(bar, Point::new(at, 90.0), TIP, WINDOW, Below).x;
        assert_eq!(x(500.0), 400.0);
        // But not beyond the ends of the widget.
        assert_eq!(x(195.0), 190.0);
        assert_eq!(x(780.0), 590.0);
    }

    #[test]
    fn one_that_fits_nowhere_starts_in_view() {
        let size = Size::new(900.0, 600.0);
        let at = place(button_at(300.0, 200.0), Point::ORIGIN, size, WINDOW, Below);
        assert_eq!((at.x, at.y), (MARGIN, MARGIN));
    }

    #[test]
    fn a_long_text_ends_after_the_last_line() {
        for long in ["word ".repeat(1000), "line\n".repeat(50), "x".repeat(3000)] {
            let (shown, lines) = fit(&long, 10, 300.0, style::SANS);
            assert_eq!(lines, 10, "{shown}");
            assert!(shown.ends_with('…'), "{shown}");
            assert_eq!(wrapped(&shown, 300.0, TEXT, style::SANS), 10, "{shown}");
        }
    }

    #[test]
    fn a_short_text_stays_as_it_is() {
        for (short, lines) in [("One line", 1), ("Two\nlines", 2), ("With\n\na gap", 3)] {
            let fitted = fit(short, 10, 300.0, style::SANS);
            assert_eq!(fitted, (short.to_string(), lines));
        }
    }

    /// The size of the text of `label` in a tooltip, or of all of it.
    fn laid_out(tip: Tip, label: Option<&str>) -> Size {
        let view: Element<'_, ()> = tip.view(false, 1.0);
        let mut ui = iced_test::Simulator::with_size(style::settings(), (800.0, 600.0), view);
        match label {
            Some(label) => ui.find(label).expect("the text").bounds().size(),
            None => ui.find("body").expect("the body").bounds().size(),
        }
    }

    #[test]
    fn a_long_title_leaves_room_for_the_detail() {
        let alone = laid_out(
            Tip::new("body").title("id").detail("VARCHAR"),
            Some("VARCHAR"),
        );
        assert!(alone.height < 20.0);
        for title in ["CONCAT(first_name, last_name) ".repeat(9), "x".repeat(300)] {
            let tip = Tip::new("body").title(title).detail("VARCHAR");
            let detail = laid_out(tip, Some("VARCHAR"));
            assert_eq!(detail.height, alone.height);
            assert!((detail.width - alone.width).abs() < 1.0, "{detail:?}");
        }
    }

    #[test]
    fn every_kind_of_line_break_counts() {
        let (shown, lines) = fit(&"ab\r".repeat(300), 10, 300.0, style::SANS);
        assert_eq!(lines, 10);
        assert_eq!(wrapped(&shown, 300.0, TEXT, style::SANS), 10);
        // Neither can a title take all lines and more.
        let tip = Tip::new("body").title("a\r".repeat(40));
        assert!(laid_out(tip, None).height < 20.0);
    }
}
