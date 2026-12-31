//! A pick list for any number of options. That of iced reads all of them at
//! every layout, to be as wide as the widest. This one has a fixed width.

use iced::advanced::widget::{Tree, tree};
use iced::advanced::{Clipboard, Layout, Shell, Widget};
use iced::advanced::{layout, mouse, overlay, renderer};
use iced::widget::pick_list;
use iced::{Element, Event, Length, Rectangle, Size, Vector};

pub fn long_pick_list<'a, T, Message>(
    options: &'a [T],
    selected: Option<T>,
    width: f32,
    on_select: impl Fn(T) -> Message + Clone + 'a,
) -> Element<'a, Message>
where
    T: Clone + ToString + PartialEq + 'a,
    Message: Clone + 'a,
{
    let none: &[T] = &[];
    let list = |options| pick_list(options, selected.clone(), on_select.clone()).width(width);
    Element::new(LongPickList {
        empty: list(none).into(),
        list: list(options).into(),
    })
}

struct LongPickList<'a, Message> {
    list: Element<'a, Message>,
    /// The same without options, which is as large.
    empty: Element<'a, Message>,
}

impl<Message> Widget<Message, iced::Theme, iced::Renderer> for LongPickList<'_, Message> {
    fn tag(&self) -> tree::Tag {
        self.list.as_widget().tag()
    }

    fn state(&self) -> tree::State {
        self.list.as_widget().state()
    }

    fn children(&self) -> Vec<Tree> {
        self.list.as_widget().children()
    }

    fn diff(&self, tree: &mut Tree) {
        self.list.as_widget().diff(tree);
    }

    fn size(&self) -> Size<Length> {
        self.list.as_widget().size()
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.empty.as_widget_mut().layout(tree, renderer, limits)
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
        self.list.as_widget_mut().update(
            tree, event, layout, cursor, renderer, clipboard, shell, viewport,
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
        let list = self.list.as_widget();
        list.mouse_interaction(tree, layout, cursor, viewport, renderer)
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
        let list = self.list.as_widget();
        list.draw(tree, renderer, theme, style, layout, cursor, viewport);
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &iced::Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, iced::Theme, iced::Renderer>> {
        let list = self.list.as_widget_mut();
        list.overlay(tree, layout, renderer, viewport, translation)
    }
}
