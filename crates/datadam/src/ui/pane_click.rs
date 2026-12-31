//! Tells which pane was clicked: a press anywhere inside, also on a button or
//! text field that uses the press itself.

use iced::advanced::widget::{Operation, Tree};
use iced::advanced::{Clipboard, Layout, Shell, Widget};
use iced::advanced::{layout, mouse, overlay, renderer};
use iced::{Element, Event, Length, Rectangle, Size, Vector, touch};

/// Sends `on_press` for a left click or touch inside `content`, after
/// `content` handled it, and whether or not `content` used it.
pub fn pane_click<'a, Message: Clone + 'a>(
    content: impl Into<Element<'a, Message>>,
    on_press: Message,
) -> Element<'a, Message> {
    Element::new(PaneClick {
        content: content.into(),
        on_press: Some(on_press),
    })
}

/// A `pane_grid` that keeps the widgets of its panes. iced only knows which panes
/// there were from the second time on that it compares them with the last frame. The
/// first time it throws the widgets away, with all that was laid out in the frame
/// before: here that happens before there is any layout.
pub fn keep_panes<'a, Message: Clone + 'a>(
    panes: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    Element::new(PaneClick {
        content: panes.into(),
        on_press: None,
    })
}

struct PaneClick<'a, Message> {
    content: Element<'a, Message>,
    on_press: Option<Message>,
}

impl<Message: Clone> Widget<Message, iced::Theme, iced::Renderer> for PaneClick<'_, Message> {
    fn children(&self) -> Vec<Tree> {
        let mut tree = Tree::new(&self.content);
        if self.on_press.is_none() {
            tree.diff(&self.content);
        }
        vec![tree]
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
        let pressed = match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                cursor.is_over(layout.bounds())
            }
            Event::Touch(touch::Event::FingerPressed { position, .. }) => {
                layout.bounds().contains(*position)
            }
            _ => false,
        };
        if let Some(on_press) = self.on_press.as_ref().filter(|_| pressed) {
            shell.publish(on_press.clone());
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

#[cfg(test)]
mod tests {
    use iced::widget::{button, column, space, text};
    use iced::{Element, Length};
    use iced_test::simulator;

    use super::pane_click;

    #[derive(Debug, Clone, PartialEq)]
    enum Msg {
        Button,
        Pane,
    }

    fn view<'a>() -> Element<'a, Msg> {
        column![
            pane_click(
                column![
                    button(text("inner")).on_press(Msg::Button),
                    space().height(40)
                ]
                .width(Length::Fixed(200.0)),
                Msg::Pane,
            ),
            text("outside"),
        ]
        .into()
    }

    #[test]
    fn a_press_on_a_button_inside_still_reports_the_pane() {
        let mut ui = simulator(view());
        ui.click("inner").unwrap();
        let sent: Vec<Msg> = ui.into_messages().collect();
        assert!(sent.contains(&Msg::Button), "{sent:?}");
        assert!(sent.contains(&Msg::Pane), "{sent:?}");
    }

    #[test]
    fn a_press_outside_reports_nothing() {
        let mut ui = simulator(view());
        ui.click("outside").unwrap();
        let sent: Vec<Msg> = ui.into_messages().collect();
        assert!(sent.is_empty(), "{sent:?}");
    }
}
