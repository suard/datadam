//! Small custom widgets that iced does not ship.

use std::cell::Cell;
use std::rc::Rc;

use iced::advanced::layout;
use iced::advanced::mouse;
use iced::advanced::overlay;
use iced::advanced::renderer;
use iced::advanced::widget::{Operation, Tree};
use iced::advanced::{Clipboard, Layout, Shell, Widget};
use iced::{Element, Event, Length, Point, Rectangle, Size, Vector, window};

/// Where the mouse cursor is in window coordinates, and how big the window
/// content is. Shared between the view and `update`, so context menus can
/// open at the cursor without a message for every mouse move.
#[derive(Clone, Debug, Default)]
pub struct Pointer {
    position: Rc<Cell<Point>>,
    bounds: Rc<Cell<Size>>,
    held: Rc<Cell<bool>>,
}

impl Pointer {
    pub fn position(&self) -> Point {
        self.position.get()
    }

    pub fn bounds(&self) -> Size {
        self.bounds.get()
    }

    /// Whether a button is down, such as while something is dragged.
    pub fn is_held(&self) -> bool {
        self.held.get()
    }
}

/// Wraps the root of the UI and records the cursor position into a [`Pointer`].
/// It is the root, so the position is never shifted by a scrollable.
pub fn track_pointer<'a, Message: 'a>(
    pointer: &Pointer,
    content: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    Element::new(Tracker {
        pointer: pointer.clone(),
        content: content.into(),
    })
}

struct Tracker<'a, Message> {
    pointer: Pointer,
    content: Element<'a, Message>,
}

impl<Message> Widget<Message, iced::Theme, iced::Renderer> for Tracker<'_, Message> {
    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let node = self
            .content
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits);
        self.pointer.bounds.set(node.size());
        node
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
        // Record before the children see the event, so a right-click handler
        // further down already sees the up-to-date position.
        if let Some(p) = cursor.position() {
            self.pointer.position.set(p);
        }
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(_)) => self.pointer.held.set(true),
            Event::Mouse(mouse::Event::ButtonReleased(_))
            | Event::Window(window::Event::Unfocused) => self.pointer.held.set(false),
            _ => {}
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
        self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}
