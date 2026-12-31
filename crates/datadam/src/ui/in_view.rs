//! The part of a long list that is in view. Each item has its own place, and
//! keeps its own widget state when the part moves: iced finds the state of a
//! widget by its position among the others, so in a row or column a tooltip or a
//! mouse that is over an item would go to the next one.

use std::collections::HashMap;
use std::ops::Range;

use iced::advanced::widget::operation::Focusable;
use iced::advanced::widget::{Id, Operation, Tree, tree};
use iced::advanced::{Clipboard, Layout, Shell, Widget};
use iced::advanced::{layout, mouse, overlay, renderer};
use iced::{Element, Event, Length, Point, Rectangle, Size, Vector};

/// One item of the list.
pub struct Item<'a, Message> {
    /// Tells it from the others, also when it is at another place.
    pub key: u64,
    /// Where it starts, from the start of the list.
    pub at: f32,
    pub content: Element<'a, Message>,
}

/// Items next to each other, in a list that is `width` wide.
pub fn columns<'a, Message: 'a>(
    width: f32,
    items: impl IntoIterator<Item = Item<'a, Message>>,
) -> Element<'a, Message> {
    Element::new(in_view(Axis::Across, width, items))
}

/// Items below each other, in a list that is `height` high.
pub fn lines<'a, Message: 'a>(
    height: f32,
    items: impl IntoIterator<Item = Item<'a, Message>>,
) -> Element<'a, Message> {
    Element::new(in_view(Axis::Down, height, items))
}

/// What a list below each other knows of items whose height is only known once they
/// were laid out. Their keys count from 0.
pub struct Measured<'a, Message> {
    pub count: usize,
    /// Between two items.
    pub spacing: f32,
    /// How high an item is, or about how high when it was never laid out.
    pub height: Box<dyn Fn(usize) -> f32 + 'a>,
    /// An item was laid out, and is this high.
    pub on_layout: Box<dyn Fn(usize, f32) + 'a>,
    pub focus: Option<Focus<'a, Message>>,
}

/// Which item has the focus. Another one that gets it is told, so that it can stay
/// in the list: without its widgets the focus is gone.
pub struct Focus<'a, Message> {
    pub last: Option<usize>,
    pub tell: Box<dyn Fn(usize) -> Message + 'a>,
}

/// Where the view starts, from the start of the list. The list tells when that is
/// another place than the one it was made for, also when nobody scrolled: iced keeps
/// how far a list was scrolled for another one that comes in its place.
pub struct OnScroll<'a, Message> {
    pub made_for: f32,
    pub tell: Box<dyn Fn(f32) -> Message + 'a>,
}

/// How much more is made than what is in view, at both ends.
const BEYOND: f32 = 60.0;

/// Which items to make: those in view, and a little around it. `most` is the greatest
/// height that the view can have.
pub fn part(
    heights: impl Iterator<Item = f32> + Clone,
    spacing: f32,
    scrolled: f32,
    most: f32,
) -> Range<usize> {
    let all: f32 = heights.clone().map(|height| height + spacing).sum();
    // The list can be shorter than when it was scrolled.
    let from = scrolled.min(all - most).max(0.0);
    let mut end = 0.0;
    let mut part = 0..0;
    for (i, height) in heights.enumerate() {
        if end >= from + most + BEYOND {
            break;
        }
        end += height + spacing;
        if end <= from - BEYOND {
            part.start = i + 1;
        }
        part.end = i + 1;
    }
    part
}

/// A part of a list, which starts at this height in it. All of the list is `height`
/// high.
pub fn part_at<'a, Message: 'a>(
    height: f32,
    at: f32,
    part: Element<'a, Message>,
    on_scroll: OnScroll<'a, Message>,
) -> Element<'a, Message> {
    let item = Item {
        key: 0,
        at,
        content: part,
    };
    let mut list = in_view(Axis::Down, height, [item]);
    list.on_scroll = Some(on_scroll);
    Element::new(list)
}

/// Items below each other, each where the ones before it end.
pub fn measured<'a, Message: 'a>(
    list: Measured<'a, Message>,
    on_scroll: OnScroll<'a, Message>,
    items: impl IntoIterator<Item = (usize, Element<'a, Message>)>,
) -> Element<'a, Message> {
    let items = items.into_iter().map(|(i, content)| Item {
        key: i as u64,
        at: 0.0,
        content,
    });
    let mut items = in_view(Axis::Down, 0.0, items);
    items.measured = Some(list);
    items.on_scroll = Some(on_scroll);
    Element::new(items)
}

fn in_view<'a, Message: 'a>(
    axis: Axis,
    length: f32,
    items: impl IntoIterator<Item = Item<'a, Message>>,
) -> InView<'a, Message> {
    let mut list = InView {
        axis,
        length,
        measured: None,
        on_scroll: None,
        keys: Vec::new(),
        places: Vec::new(),
        contents: Vec::new(),
    };
    for item in items {
        list.keys.push(item.key);
        list.places.push(item.at);
        list.contents.push(item.content);
    }
    list
}

#[derive(Clone, Copy)]
enum Axis {
    Across,
    Down,
}

struct InView<'a, Message> {
    axis: Axis,
    /// That of the whole list.
    length: f32,
    /// Instead of the `length` and the `places`.
    measured: Option<Measured<'a, Message>>,
    on_scroll: Option<OnScroll<'a, Message>>,
    keys: Vec<u64>,
    places: Vec<f32>,
    contents: Vec<Element<'a, Message>>,
}

impl<Message> InView<'_, Message> {
    /// Lays out each item where the ones before it end.
    fn layout_measured(
        &mut self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let Some(list) = &self.measured else {
            return layout::Node::default();
        };
        let mut size = Size::ZERO;
        let mut nodes = Vec::new();
        let items = self.contents.iter_mut().zip(&mut tree.children);
        let mut items = self.keys.iter().zip(items).peekable();
        for i in 0..list.count {
            if i > 0 {
                size.height += list.spacing;
            }
            if let Some((_, (content, tree))) = items.next_if(|(key, _)| **key == i as u64) {
                let node = content.as_widget_mut().layout(tree, renderer, limits);
                (list.on_layout)(i, node.size().height);
                size.width = size.width.max(node.size().width);
                nodes.push(node.move_to(Point::new(0.0, size.height)));
            }
            size.height += (list.height)(i);
        }
        layout::Node::with_children(size, nodes)
    }

    /// Tells which item has the focus, when it is another one.
    fn tell_focus(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        shell: &mut Shell<'_, Message>,
    ) {
        let focus = self.measured.as_ref().and_then(|list| list.focus.as_ref());
        let Some(told) = focus else { return };
        let items = self.contents.iter_mut().zip(&mut tree.children);
        for ((key, (content, tree)), layout) in self.keys.iter().zip(items).zip(layout.children()) {
            let mut focus = HasFocus(false);
            content
                .as_widget_mut()
                .operate(tree, layout, renderer, &mut focus);
            if focus.0 {
                if told.last != Some(*key as usize) {
                    shell.publish((told.tell)(*key as usize));
                }
                return;
            }
        }
    }
}

/// Whether one of the widgets has the focus.
struct HasFocus(bool);

impl Operation for HasFocus {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        operate(self);
    }

    fn focusable(&mut self, _: Option<&Id>, _: Rectangle, state: &mut dyn Focusable) {
        self.0 |= state.is_focused();
    }
}

/// The key of each child of the tree.
struct Keys(Vec<u64>);

impl<Message> Widget<Message, iced::Theme, iced::Renderer> for InView<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<Keys>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(Keys(self.keys.clone()))
    }

    fn children(&self) -> Vec<Tree> {
        self.contents.iter().map(Tree::new).collect()
    }

    fn diff(&self, tree: &mut Tree) {
        let Keys(keys) = tree.state.downcast_mut();
        if *keys != self.keys {
            let before = std::mem::replace(keys, self.keys.clone());
            let children = std::mem::take(&mut tree.children);
            let mut before: HashMap<u64, Tree> = before.into_iter().zip(children).collect();
            let kept = self.keys.iter().zip(&self.contents);
            tree.children = kept
                .map(|(key, content)| before.remove(key).unwrap_or_else(|| Tree::new(content)))
                .collect();
        }
        tree.diff_children(&self.contents);
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Shrink, Length::Shrink)
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let room = limits.max();
        let room = match self.axis {
            Axis::Across => Size::new(f32::INFINITY, room.height),
            Axis::Down => Size::new(room.width, f32::INFINITY),
        };
        let limits = layout::Limits::new(Size::ZERO, room);
        if self.measured.is_some() {
            return self.layout_measured(tree, renderer, &limits);
        }
        let mut size = match self.axis {
            Axis::Across => Size::new(self.length, 0.0),
            Axis::Down => Size::new(0.0, self.length),
        };
        let items = self.contents.iter_mut().zip(&mut tree.children);
        let nodes = items
            .zip(&self.places)
            .map(|((content, tree), &at)| {
                let node = content.as_widget_mut().layout(tree, renderer, &limits);
                match self.axis {
                    Axis::Across => {
                        size.height = size.height.max(node.size().height);
                        node.move_to(Point::new(at, 0.0))
                    }
                    Axis::Down => {
                        size.width = size.width.max(node.size().width);
                        node.move_to(Point::new(0.0, at))
                    }
                }
            })
            .collect();
        layout::Node::with_children(size, nodes)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn Operation,
    ) {
        operation.container(None, layout.bounds());
        operation.traverse(&mut |operation| {
            let items = self.contents.iter_mut().zip(&mut tree.children);
            for ((content, tree), layout) in items.zip(layout.children()) {
                content
                    .as_widget_mut()
                    .operate(tree, layout, renderer, operation);
            }
        });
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
        let items = self.contents.iter_mut().zip(&mut tree.children);
        for ((content, tree), layout) in items.zip(layout.children()) {
            content.as_widget_mut().update(
                tree, event, layout, cursor, renderer, clipboard, shell, viewport,
            );
        }
        if matches!(
            event,
            Event::Mouse(_) | Event::Touch(_) | Event::Keyboard(_)
        ) {
            self.tell_focus(tree, layout, renderer, shell);
        }
        if let Some(on_scroll) = &self.on_scroll {
            let from = (viewport.y - layout.bounds().y).max(0.0);
            if (from - on_scroll.made_for).abs() > 0.5 {
                shell.publish((on_scroll.tell)(from));
            }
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
        let items = self.contents.iter().zip(&tree.children);
        items
            .zip(layout.children())
            .map(|((content, tree), layout)| {
                content
                    .as_widget()
                    .mouse_interaction(tree, layout, cursor, viewport, renderer)
            })
            .max()
            .unwrap_or_default()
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
        let items = self.contents.iter().zip(&tree.children);
        for ((content, tree), layout) in items.zip(layout.children()) {
            if layout.bounds().intersects(viewport) {
                content
                    .as_widget()
                    .draw(tree, renderer, theme, style, layout, cursor, viewport);
            }
        }
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &iced::Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, iced::Theme, iced::Renderer>> {
        overlay::from_children(
            &mut self.contents,
            tree,
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Remembers for which item its state was made.
    struct Made(u64);

    impl Widget<(), iced::Theme, iced::Renderer> for Made {
        fn tag(&self) -> tree::Tag {
            tree::Tag::of::<u64>()
        }

        fn state(&self) -> tree::State {
            tree::State::new(self.0)
        }

        fn size(&self) -> Size<Length> {
            Size::new(Length::Shrink, Length::Shrink)
        }

        fn layout(&mut self, _: &mut Tree, _: &iced::Renderer, _: &layout::Limits) -> layout::Node {
            layout::Node::new(Size::ZERO)
        }

        fn draw(
            &self,
            _: &Tree,
            _: &mut iced::Renderer,
            _: &iced::Theme,
            _: &renderer::Style,
            _: Layout<'_>,
            _: mouse::Cursor,
            _: &Rectangle,
        ) {
        }
    }

    fn list(shown: &[u64]) -> Element<'static, ()> {
        let item = |&key: &u64| Item {
            key,
            at: key as f32 * 10.0,
            content: Element::new(Made(key)),
        };
        columns(1_000.0, shown.iter().map(item))
    }

    #[test]
    fn an_item_keeps_its_own_state_when_the_part_in_view_moves() {
        let mut tree = Tree::new(list(&[0, 1, 2, 3]));
        let parts: [&[u64]; 6] = [&[1, 2, 3, 4], &[8, 9], &[7, 8, 9], &[7, 5, 9], &[], &[3]];
        for shown in parts {
            tree.diff(list(shown));
            let made: Vec<u64> = tree
                .children
                .iter()
                .map(|c| *c.state.downcast_ref())
                .collect();
            assert_eq!(made, shown);
        }
    }
}
