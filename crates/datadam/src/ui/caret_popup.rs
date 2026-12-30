//! A popup next to the caret of a text editor. The editor keeps the focus, so
//! typing goes on while it is open.

use iced::advanced::input_method::InputMethod;
use iced::advanced::widget::{Operation, Tree, tree};
use iced::advanced::{Clipboard, Layout, Shell, Widget};
use iced::advanced::{layout, mouse, overlay, renderer};
use iced::{Element, Event, Length, Point, Rectangle, Size, Vector, window};

/// Between the line of the caret and the popup.
const GAP: f32 = 4.0;
/// Between the popup and the edge of the window.
const MARGIN: f32 = 8.0;

pub struct Popup<'a, Message> {
    pub content: Element<'a, Message>,
    /// How far before the caret it starts: the width of the word being typed,
    /// so that it stays in place while that grows.
    pub back: f32,
    /// The most height it can get. Whether it goes below or above the line
    /// depends on this, so a list that gets shorter does not jump.
    pub max_height: f32,
    /// How far (0 to 1) it has slid into place.
    pub shown: f32,
}

/// `editor` with a popup at its caret. Shows nothing while the editor has no
/// focus or its caret is scrolled out of view.
pub fn caret_popup<'a, Message: 'a>(
    editor: impl Into<Element<'a, Message>>,
    popup: Option<Popup<'a, Message>>,
) -> Element<'a, Message> {
    let mut children = vec![editor.into()];
    let place = popup.map(|popup| {
        children.push(popup.content);
        Place {
            back: popup.back,
            max_height: popup.max_height,
            shown: popup.shown,
        }
    });
    Element::new(CaretPopup { children, place })
}

#[derive(Clone, Copy)]
struct Place {
    back: f32,
    max_height: f32,
    shown: f32,
}

struct CaretPopup<'a, Message> {
    /// The editor, and the popup when there is one.
    children: Vec<Element<'a, Message>>,
    place: Option<Place>,
}

/// Where the caret is, in the coordinates of the layout.
type Caret = Option<Rectangle>;

impl<Message> Widget<Message, iced::Theme, iced::Renderer> for CaretPopup<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<Caret>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(Caret::None)
    }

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
        self.children[0]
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
        self.children[0].as_widget_mut().operate(
            &mut tree.children[0],
            layout,
            renderer,
            operation,
        );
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
        // The editor tells its caret only to input methods, once per frame.
        // Set apart what another widget told them, to know which one it is.
        let others = std::mem::replace(shell.input_method_mut(), InputMethod::Disabled);
        self.children[0].as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
        if let Event::Window(window::Event::RedrawRequested(_)) = event {
            let caret = match shell.input_method() {
                InputMethod::Enabled { cursor, .. } => Some(*cursor),
                InputMethod::Disabled => None,
            };
            let last = tree.state.downcast_mut::<Caret>();
            if *last != caret {
                *last = caret;
                if self.place.is_some() {
                    // Moves the popup in this same frame.
                    shell.invalidate_layout();
                }
            }
        }
        shell.input_method_mut().merge(&others);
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
        self.children[0].as_widget().draw(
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
        _renderer: &iced::Renderer,
        _viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, iced::Theme, iced::Renderer>> {
        let place = self.place?;
        let caret = (*tree.state.downcast_ref::<Caret>())?;
        let bounds = layout.bounds();
        let in_view = caret.y + caret.height > bounds.y && caret.y < bounds.y + bounds.height;
        if !in_view {
            return None;
        }
        Some(overlay::Element::new(Box::new(Overlay {
            content: self.children.get_mut(1)?,
            tree: tree.children.get_mut(1)?,
            caret: caret + translation,
            place,
        })))
    }
}

struct Overlay<'a, 'b, Message> {
    content: &'b mut Element<'a, Message>,
    tree: &'b mut Tree,
    caret: Rectangle,
    place: Place,
}

/// Below the line of the caret, or above it when only there is room.
fn position(caret: Rectangle, place: Place, popup: Size, window: Size) -> Point {
    let below = caret.y + caret.height + GAP;
    let room_below = window.height - MARGIN - below;
    let room_above = caret.y - GAP - MARGIN;
    let slide = (1.0 - place.shown) * 6.0;
    let y = if room_below >= place.max_height || room_below >= room_above {
        below - slide
    } else {
        caret.y - GAP - popup.height + slide
    };
    let x = (caret.x - place.back)
        .min(window.width - MARGIN - popup.width)
        .max(MARGIN);
    Point::new(x, y)
}

impl<Message> overlay::Overlay<Message, iced::Theme, iced::Renderer> for Overlay<'_, '_, Message> {
    fn layout(&mut self, renderer: &iced::Renderer, bounds: Size) -> layout::Node {
        let limits = layout::Limits::new(
            Size::ZERO,
            Size::new(bounds.width - 2.0 * MARGIN, self.place.max_height),
        );
        let node = self
            .content
            .as_widget_mut()
            .layout(self.tree, renderer, &limits);
        let at = position(self.caret, self.place, node.size(), bounds);
        node.move_to(at)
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
            &Rectangle::with_size(Size::INFINITE),
        );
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

    fn update(
        &mut self,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
    ) {
        self.content.as_widget_mut().update(
            self.tree,
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            shell,
            &layout.bounds(),
        );
        // The editor would lose its focus by a press next to it, and scroll.
        let taken = matches!(
            event,
            Event::Mouse(mouse::Event::ButtonPressed(_) | mouse::Event::WheelScrolled { .. })
        );
        if taken && cursor.is_over(layout.bounds()) {
            shell.capture_event();
        }
    }

    fn mouse_interaction(
        &self,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        if !cursor.is_over(layout.bounds()) {
            return mouse::Interaction::None;
        }
        // Never `None` here: what is below would see the mouse too.
        self.content
            .as_widget()
            .mouse_interaction(self.tree, layout, cursor, &layout.bounds(), renderer)
            .max(mouse::Interaction::Idle)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WINDOW: Size = Size::new(800.0, 600.0);

    fn at(x: f32, y: f32, height: f32) -> Point {
        let caret = Rectangle::new(Point::new(x, y), Size::new(1.0, 18.0));
        let place = Place {
            back: 24.0,
            max_height: 260.0,
            shown: 1.0,
        };
        position(caret, place, Size::new(400.0, height), WINDOW)
    }

    #[test]
    fn it_starts_below_the_word() {
        assert_eq!(at(124.0, 100.0, 260.0), Point::new(100.0, 122.0));
    }

    #[test]
    fn low_in_the_window_it_goes_above_the_line_and_stays_there() {
        assert_eq!(at(124.0, 500.0, 260.0), Point::new(100.0, 236.0));
        // A short list would fit below, but it was above.
        assert_eq!(at(124.0, 500.0, 40.0), Point::new(100.0, 456.0));
    }

    #[test]
    fn it_stays_inside_the_window() {
        assert_eq!(at(700.0, 100.0, 260.0).x, 392.0);
        assert_eq!(at(10.0, 100.0, 260.0).x, 8.0);
    }
}
