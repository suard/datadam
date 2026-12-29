//! A scrollable that the app can scroll in the same frame as it changes what is
//! in it. With a task the scrolling would come a frame later, and what should
//! stay in place would jump there and back.

use iced::advanced::widget::operation::scrollable::{AbsoluteOffset, scroll_to};
use iced::advanced::widget::{Id, Operation, Tree, tree};
use iced::advanced::{Clipboard, Layout, Shell, Widget};
use iced::advanced::{layout, mouse, overlay, renderer};
use iced::{Element, Event, Length, Point, Rectangle, Size, Vector, window};

/// What was scrolled last: which content, and how many times it was asked.
pub type Turn = (u64, u64);

/// Scrolls the scrollable `id` in `content` to `offset` each time `turn` is
/// another one, and sends `on_resize` while its size is not `size`.
pub fn scroll_at<'a, Message: 'a>(
    content: impl Into<Element<'a, Message>>,
    id: Id,
    turn: Turn,
    offset: Point,
    size: Size,
    on_resize: impl Fn(Size) -> Message + 'a,
) -> Element<'a, Message> {
    Element::new(ScrollAt {
        content: content.into(),
        id,
        turn,
        offset,
        size,
        on_resize: Box::new(on_resize),
    })
}

struct ScrollAt<'a, Message> {
    content: Element<'a, Message>,
    id: Id,
    turn: Turn,
    offset: Point,
    size: Size,
    on_resize: Box<dyn Fn(Size) -> Message + 'a>,
}

impl<Message> Widget<Message, iced::Theme, iced::Renderer> for ScrollAt<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<Option<Turn>>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(None::<Turn>)
    }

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
        let content = self.content.as_widget_mut();
        let child = &mut tree.children[0];
        let node = content.layout(child, renderer, limits);
        let last = tree.state.downcast_mut::<Option<Turn>>();
        if *last != Some(self.turn) {
            *last = Some(self.turn);
            let offset = AbsoluteOffset {
                x: Some(self.offset.x),
                y: Some(self.offset.y),
            };
            let mut scroll = scroll_to::<()>(self.id.clone(), offset);
            content.operate(child, Layout::new(&node), renderer, &mut scroll);
        }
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
        let size = layout.bounds().size();
        if let Event::Window(window::Event::RedrawRequested(_)) = event
            && size != self.size
        {
            shell.publish((self.on_resize)(size));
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
