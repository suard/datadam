//! The part of a long list that is in view. Each item has its own place, and
//! keeps its own widget state when the part moves: iced finds the state of a
//! widget by its position among the others, so in a row or column a tooltip or a
//! mouse that is over an item would go to the next one.

use std::collections::HashMap;

use iced::advanced::widget::{Operation, Tree, tree};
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
    in_view(Axis::Across, width, items)
}

/// Items below each other, in a list that is `height` high.
pub fn lines<'a, Message: 'a>(
    height: f32,
    items: impl IntoIterator<Item = Item<'a, Message>>,
) -> Element<'a, Message> {
    in_view(Axis::Down, height, items)
}

fn in_view<'a, Message: 'a>(
    axis: Axis,
    length: f32,
    items: impl IntoIterator<Item = Item<'a, Message>>,
) -> Element<'a, Message> {
    let mut list = InView {
        axis,
        length,
        keys: Vec::new(),
        places: Vec::new(),
        contents: Vec::new(),
    };
    for item in items {
        list.keys.push(item.key);
        list.places.push(item.at);
        list.contents.push(item.content);
    }
    Element::new(list)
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
    keys: Vec<u64>,
    places: Vec<f32>,
    contents: Vec<Element<'a, Message>>,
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
