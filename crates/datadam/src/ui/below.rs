//! A small text right below a widget, in the space that is there already: it
//! can come and go without moving anything.

use iced::advanced::widget::{Operation, Tree};
use iced::advanced::{Clipboard, Layout, Shell, Widget};
use iced::advanced::{layout, mouse, overlay, renderer};
use iced::widget::{space, text};
use iced::{Element, Event, Length, Point, Rectangle, Size, Vector};

use crate::app::Message;
use crate::ui::style;

/// How much room it takes below the widget.
pub const HEIGHT: f32 = 16.0;

/// `content`, with `words` below it when there are any. What has to be done
/// about it is said by its colour too, but never by that alone.
pub fn with_words_below<'a>(
    content: impl Into<Element<'a, Message>>,
    words: Option<&'a str>,
) -> Element<'a, Message> {
    let words = match words {
        Some(words) => text(words)
            .size(style::size::SMALL)
            .style(style::caution_text)
            .wrapping(text::Wrapping::None)
            .into(),
        None => space().into(),
    };
    Element::new(Below {
        children: [content.into(), words],
    })
}

struct Below<'a> {
    children: [Element<'a, Message>; 2],
}

impl Widget<Message, iced::Theme, iced::Renderer> for Below<'_> {
    fn children(&self) -> Vec<Tree> {
        self.children.iter().map(Tree::new).collect()
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(&self.children);
    }

    fn size(&self) -> Size<Length> {
        self.children[0].as_widget().size()
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let [content, words] = &mut self.children;
        let [content_tree, words_tree] = &mut tree.children[..] else {
            unreachable!("two children")
        };
        let content = content
            .as_widget_mut()
            .layout(content_tree, renderer, limits);
        let size = content.size();
        let room = layout::Limits::new(Size::ZERO, Size::new(size.width, HEIGHT));
        let words = words.as_widget_mut().layout(words_tree, renderer, &room);
        // Only the widget itself counts for what is around it.
        layout::Node::with_children(
            size,
            vec![content, words.move_to(Point::new(0.0, size.height))],
        )
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn Operation,
    ) {
        for ((child, tree), layout) in self
            .children
            .iter_mut()
            .zip(&mut tree.children)
            .zip(layout.children())
        {
            child
                .as_widget_mut()
                .operate(tree, layout, renderer, operation);
        }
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
        self.children[0].as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout.child(0),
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
        self.children[0].as_widget().mouse_interaction(
            &tree.children[0],
            layout.child(0),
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
        for ((child, tree), layout) in self
            .children
            .iter()
            .zip(&tree.children)
            .zip(layout.children())
        {
            child
                .as_widget()
                .draw(tree, renderer, theme, style, layout, cursor, viewport);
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
        self.children[0].as_widget_mut().overlay(
            &mut tree.children[0],
            layout.child(0),
            renderer,
            viewport,
            translation,
        )
    }
}
