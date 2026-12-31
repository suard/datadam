//! The tabs next to each other. When they do not fit they scroll, with a fade at
//! each end that hides more of them. A thin scrollbar above them is there while
//! the mouse is over the tabs or they scroll.

use std::time::{Duration, Instant};

use iced::advanced::widget::operation::scrollable::{AbsoluteOffset, Scrollable};
use iced::advanced::widget::{Id, Operation, Tree, tree};
use iced::advanced::{Clipboard, Layout, Renderer as _, Shell, Widget};
use iced::advanced::{layout, mouse, overlay, renderer};
use iced::widget::scrollable::{Direction, Scrollbar};
use iced::widget::{row, scrollable};
use iced::{Animation, Border, Color, Element, Event, Fill, Length, Rectangle, Size, Vector};
use iced::{Radians, gradient, window};

use crate::ui::style;
use crate::worker::TabId;

/// The room above the tabs, all of which takes the mouse for the scrollbar.
const STRIP: f32 = 7.0;
const BAR: f32 = 2.0;
const LEAST_THUMB: f32 = 24.0;
const FADE: f32 = 24.0;
const GAP: f32 = 4.0;
/// How far a line of the mouse wheel scrolls, as in iced.
const LINE: f32 = 60.0;
/// How long the scrollbar takes to come and go.
const COMES: Duration = Duration::from_millis(200);
/// How long it stays after the tabs scrolled without the mouse over them.
const STAYS: Duration = Duration::from_millis(1000);

/// The active tab, which is kept in view.
#[derive(Clone, Copy)]
pub struct Active {
    /// Its place between the tabs.
    pub at: usize,
    pub id: TabId,
    /// Another number brings it into view again.
    pub shown: u64,
}

/// Without `animate` the scrollbar comes and goes at once.
pub fn tab_strip<'a, Message: 'a>(
    tabs: Vec<Element<'a, Message>>,
    active: Option<Active>,
    animate: bool,
) -> Element<'a, Message> {
    let content = scrollable(row(tabs).spacing(GAP))
        .direction(Direction::Horizontal(Scrollbar::hidden()))
        .width(Fill);
    Element::new(TabStrip {
        content: content.into(),
        active,
        animate,
    })
}

struct TabStrip<'a, Message> {
    content: Element<'a, Message>,
    active: Option<Active>,
    animate: bool,
}

/// How far the tabs are scrolled, and how wide the view and all tabs are.
#[derive(Clone, Copy, Default, PartialEq)]
struct Scroll {
    offset: f32,
    view: f32,
    content: f32,
}

impl Scroll {
    /// How far the tabs can scroll: 0 when they fit.
    fn most(self) -> f32 {
        (self.content - self.view).max(0.0)
    }

    /// Where the thumb starts and how long it is, when the tabs do not fit.
    fn thumb(self) -> Option<(f32, f32)> {
        (self.most() > 0.0).then(|| {
            let length = (self.view * self.view / self.content)
                .max(LEAST_THUMB)
                .min(self.view);
            (self.offset / self.most() * (self.view - length), length)
        })
    }

    /// The offset for which the thumb starts at `start`.
    fn with_thumb_at(self, start: f32) -> f32 {
        let room = self.thumb().map_or(0.0, |(_, length)| self.view - length);
        if room <= 0.0 {
            return 0.0;
        }
        (start / room).clamp(0.0, 1.0) * self.most()
    }

    /// The offset that shows the tab from `start` to `end`, clear of the fades.
    fn showing(self, start: f32, end: f32) -> f32 {
        let (first, last) = (end + FADE - self.view, start - FADE);
        // A tab that is wider than the view shows its start.
        self.offset.max(first).min(last).clamp(0.0, self.most())
    }

    /// Whether anything of the tab from `start` to `end` is in view.
    fn shows(self, start: f32, end: f32) -> bool {
        start < self.offset + self.view && end > self.offset
    }
}

struct State {
    scroll: Scroll,
    /// Where on the thumb the mouse holds it.
    grabbed: Option<f32>,
    over: bool,
    over_bar: bool,
    /// The tabs scrolled since the last frame.
    scrolled: bool,
    /// Until when the scrollbar stays because they scrolled.
    stays: Option<Instant>,
    bar: Animation<bool>,
    /// The time of the last frame.
    now: Instant,
    /// The active tab as it was scrolled into view.
    shown: Option<Shown>,
    /// Where it started then, or later when other tabs closed.
    start: f32,
}

/// When one of these changes, the active tab is scrolled into view.
#[derive(Clone, Copy, PartialEq)]
struct Shown {
    id: TabId,
    number: u64,
    width: f32,
    view: f32,
}

impl State {
    fn new() -> Self {
        Self {
            scroll: Scroll::default(),
            grabbed: None,
            over: false,
            over_bar: false,
            scrolled: false,
            stays: None,
            bar: Animation::new(false).duration(COMES),
            now: Instant::now(),
            shown: None,
            start: 0.0,
        }
    }

    /// Lets the scrollbar come or go, at the start of a frame.
    fn frame<Message>(&mut self, now: Instant, animate: bool, shell: &mut Shell<'_, Message>) {
        self.now = now;
        if std::mem::take(&mut self.scrolled) {
            self.stays = Some(now + STAYS);
        }
        self.stays = self.stays.filter(|until| now < *until);
        let wanted = self.over || self.grabbed.is_some() || self.stays.is_some();
        if self.bar.value() != wanted {
            self.bar.go_mut(wanted, now);
        }
        if animate && self.bar.is_animating(now) {
            shell.request_redraw();
        } else if let Some(until) = self.stays {
            shell.request_redraw_at(until);
        }
    }

    /// How much of the scrollbar's colour there is, from 0 to 1.
    fn bar(&self, animate: bool) -> f32 {
        if animate {
            self.bar.interpolate(0.0, 1.0, self.now)
        } else {
            f32::from(u8::from(self.bar.value()))
        }
    }
}

/// Scrolls the tabs when `to` is set, and reads how far they are scrolled.
struct Sync {
    to: Option<f32>,
    scroll: Scroll,
}

impl Operation for Sync {
    fn traverse(&mut self, _operate: &mut dyn FnMut(&mut dyn Operation)) {}

    fn scrollable(
        &mut self,
        _id: Option<&Id>,
        bounds: Rectangle,
        content_bounds: Rectangle,
        translation: Vector,
        state: &mut dyn Scrollable,
    ) {
        if let Some(x) = self.to {
            state.scroll_to(AbsoluteOffset {
                x: Some(x),
                y: None,
            });
        }
        self.scroll = Scroll {
            offset: self.to.unwrap_or(translation.x),
            view: bounds.width,
            content: content_bounds.width,
        };
    }
}

impl<Message> TabStrip<'_, Message> {
    /// `layout` is that of the scrollable.
    fn sync(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        to: Option<f32>,
    ) {
        let mut sync = Sync {
            to,
            scroll: Scroll::default(),
        };
        let content = self.content.as_widget_mut();
        content.operate(&mut tree.children[0], layout, renderer, &mut sync);
        let state = tree.state.downcast_mut::<State>();
        state.scrolled |= state.scroll.offset != sync.scroll.offset;
        state.scroll = sync.scroll;
    }

    /// `before` is how far the tabs were scrolled at the last layout.
    fn show_active(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        before: Scroll,
    ) {
        let tabs = layout.children().next();
        let tab = self.active.and_then(|active| {
            let tab = tabs?.children().nth(active.at)?.bounds();
            Some((active, tab))
        });
        let state = tree.state.downcast_mut::<State>();
        let scroll = state.scroll;
        let shown = tab.map(|(active, tab)| Shown {
            id: active.id,
            number: active.shown,
            width: tab.width,
            view: scroll.view,
        });
        let start = tab.map_or(0.0, |(_, tab)| tab.x - layout.bounds().x);
        // A tab before it closed. When the user scrolled away from the active
        // one, it stays out of view.
        let moved = start != state.start
            && state
                .shown
                .is_some_and(|s| before.shows(state.start, state.start + s.width));
        state.start = start;
        if state.shown == shown && !moved {
            return;
        }
        state.shown = shown;
        if let Some((_, tab)) = tab {
            let to = scroll.showing(start, start + tab.width);
            self.sync(tree, layout, renderer, Some(to));
        }
    }
}

fn strip(bounds: Rectangle) -> Rectangle {
    Rectangle {
        height: STRIP,
        ..bounds
    }
}

impl<Message> Widget<Message, iced::Theme, iced::Renderer> for TabStrip<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::new())
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn size(&self) -> Size<Length> {
        Size::new(Fill, Length::Shrink)
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let limits = limits.shrink(Size::new(0.0, STRIP));
        let node = self
            .content
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, &limits);
        let before = tree.state.downcast_ref::<State>().scroll;
        self.sync(tree, Layout::new(&node), renderer, None);
        self.show_active(tree, Layout::new(&node), renderer, before);
        let size = node.size();
        layout::Node::with_children(
            Size::new(size.width, size.height + STRIP),
            vec![node.translate(Vector::new(0.0, STRIP))],
        )
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn Operation,
    ) {
        let content = layout.children().next().unwrap();
        self.content
            .as_widget_mut()
            .operate(&mut tree.children[0], content, renderer, operation);
        self.sync(tree, content, renderer, None);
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
        let content = layout.children().next().unwrap();
        let bounds = layout.bounds();
        let state = tree.state.downcast_mut::<State>();
        let scroll = state.scroll;
        let thumb = scroll.thumb();

        let over_bar = thumb.is_some() && cursor.is_over(strip(bounds));
        let over = thumb.is_some() && cursor.is_over(bounds);
        if (state.over, state.over_bar) != (over, over_bar) {
            (state.over, state.over_bar) = (over, over_bar);
            shell.request_redraw();
        }
        if thumb.is_none() {
            state.grabbed = None;
        }

        let to = match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) if over_bar => {
                cursor.position().zip(thumb).map(|(at, (start, length))| {
                    let on_thumb = at.x - bounds.x - start;
                    // Next to the thumb, its middle comes to the mouse.
                    let held = if (0.0..=length).contains(&on_thumb) {
                        on_thumb
                    } else {
                        length / 2.0
                    };
                    state.grabbed = Some(held);
                    scroll.with_thumb_at(at.x - bounds.x - held)
                })
            }
            Event::Mouse(mouse::Event::CursorMoved { position }) => state
                .grabbed
                .map(|held| scroll.with_thumb_at(position.x - bounds.x - held)),
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left))
                if state.grabbed.take().is_some() =>
            {
                Some(scroll.offset)
            }
            Event::Mouse(mouse::Event::WheelScrolled { delta })
                if thumb.is_some() && cursor.is_over(bounds) =>
            {
                let (x, y) = match *delta {
                    mouse::ScrollDelta::Lines { x, y } => (x * LINE, y * LINE),
                    mouse::ScrollDelta::Pixels { x, y } => (x, y),
                };
                // A wheel goes up and down, a touchpad both ways.
                let by = if x.abs() >= y.abs() { x } else { y };
                Some((scroll.offset - by).clamp(0.0, scroll.most()))
            }
            _ => None,
        };
        if let Some(to) = to {
            self.sync(tree, content, renderer, Some(to));
            shell.capture_event();
            shell.request_redraw();
            return;
        }

        self.content.as_widget_mut().update(
            &mut tree.children[0],
            event,
            content,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
        // A finger scrolls them too.
        self.sync(tree, content, renderer, None);
        let state = tree.state.downcast_mut::<State>();
        if let Event::Window(window::Event::RedrawRequested(now)) = event {
            state.frame(*now, self.animate, shell);
        } else if state.scrolled {
            shell.request_redraw();
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        if tree.state.downcast_ref::<State>().grabbed.is_some() {
            return mouse::Interaction::Idle;
        }
        self.content.as_widget().mouse_interaction(
            &tree.children[0],
            layout.children().next().unwrap(),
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
        defaults: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let content = layout.children().next().unwrap();
        self.content.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            defaults,
            content,
            cursor,
            viewport,
        );
        let state = tree.state.downcast_ref::<State>();
        let scroll = state.scroll;
        let Some((start, length)) = scroll.thumb() else {
            return;
        };
        let bounds = layout.bounds();
        // Above the tabs, which are in a layer of their own.
        renderer.with_layer(bounds, |renderer| {
            let tabs = content.bounds();
            let color = theme.extended_palette().background.base.color;
            let ends = [
                (tabs.x, scroll.offset, 90.0_f32),
                (
                    tabs.x + tabs.width - FADE,
                    scroll.most() - scroll.offset,
                    270.0,
                ),
            ];
            for (x, hidden, angle) in ends {
                // It comes up while the first tab goes out of view.
                let strength = (hidden / FADE).clamp(0.0, 1.0);
                if strength == 0.0 {
                    continue;
                }
                let fade = gradient::Linear::new(Radians(angle.to_radians()))
                    .add_stop(0.0, color.scale_alpha(strength))
                    .add_stop(1.0, Color { a: 0.0, ..color });
                renderer.fill_quad(
                    renderer::Quad {
                        bounds: Rectangle {
                            x,
                            width: FADE,
                            ..tabs
                        },
                        ..renderer::Quad::default()
                    },
                    fade,
                );
            }
            let shown = state.bar(self.animate);
            if shown == 0.0 {
                return;
            }
            let lit = state.over_bar || state.grabbed.is_some();
            renderer.fill_quad(
                renderer::Quad {
                    bounds: Rectangle {
                        x: bounds.x + start,
                        y: bounds.y,
                        width: length,
                        height: BAR,
                    },
                    border: Border::default().rounded(BAR / 2.0),
                    ..renderer::Quad::default()
                },
                style::tab_scrollbar(theme, lit).scale_alpha(shown),
            );
        });
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &iced::Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, iced::Theme, iced::Renderer>> {
        self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            layout.children().next().unwrap(),
            renderer,
            viewport,
            translation,
        )
    }
}
