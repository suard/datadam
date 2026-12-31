//! Content of a scrollable of which the left part does not scroll sideways. It
//! is drawn where the scrollable is now, so it never trails a frame behind, as
//! it would when the app moved it after a message.

use iced::advanced::widget::{Operation, Tree};
use iced::advanced::{Clipboard, Layout, Renderer as _, Shell, Widget};
use iced::advanced::{layout, mouse, overlay, renderer};
use iced::{Element, Event, Length, Point, Rectangle, Size, Vector};

/// Puts `left` and `rest` side by side, and keeps `left` in view on top of
/// `rest`. `left` needs a background, and cannot have an overlay.
pub fn frozen<'a, Message: 'a>(
    left: impl Into<Element<'a, Message>>,
    rest: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    Element::new(Frozen {
        parts: [left.into(), rest.into()],
    })
}

struct Frozen<'a, Message> {
    /// The left part and the rest.
    parts: [Element<'a, Message>; 2],
}

/// The layouts of the left part and the rest.
fn parts(layout: Layout<'_>) -> [Layout<'_>; 2] {
    [layout.child(0), layout.child(1)]
}

/// How far the left part is from its own place, to be in view.
fn shift(left: Layout<'_>, viewport: &Rectangle) -> Vector {
    Vector::new((viewport.x - left.bounds().x).max(0.0), 0.0)
}

/// The cursor for the left part, in its own place, and for the rest, which
/// does not notice the mouse behind the left part.
fn cursors(cursor: mouse::Cursor, left: Layout<'_>, shift: Vector) -> [mouse::Cursor; 2] {
    let own = cursor - shift;
    if own.is_over(left.bounds()) {
        [own, mouse::Cursor::Unavailable]
    } else {
        [own, cursor]
    }
}

impl<Message> Widget<Message, iced::Theme, iced::Renderer> for Frozen<'_, Message> {
    fn children(&self) -> Vec<Tree> {
        self.parts.iter().map(Tree::new).collect()
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(&self.parts);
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
        let limits = limits.loose();
        let [left, rest] = &mut self.parts;
        let [left_tree, rest_tree] = &mut tree.children[..] else {
            unreachable!("two parts");
        };
        let left = left.as_widget_mut().layout(left_tree, renderer, &limits);
        let width = left.size().width;
        let limits = limits.shrink(Size::new(width, 0.0));
        let rest = rest.as_widget_mut().layout(rest_tree, renderer, &limits);
        let size = Size::new(
            width + rest.size().width,
            left.size().height.max(rest.size().height),
        );
        let rest = rest.move_to(Point::new(width, 0.0));
        layout::Node::with_children(size, vec![left, rest])
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn Operation,
    ) {
        operation.traverse(&mut |operation| {
            for ((part, tree), layout) in self
                .parts
                .iter_mut()
                .zip(&mut tree.children)
                .zip(parts(layout))
            {
                part.as_widget_mut()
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
        let layouts = parts(layout);
        let shift = shift(layouts[0], viewport);
        let cursors = cursors(cursor, layouts[0], shift);
        let viewports = [*viewport - shift, *viewport];
        for (i, part) in self.parts.iter_mut().enumerate() {
            part.as_widget_mut().update(
                &mut tree.children[i],
                event,
                layouts[i],
                cursors[i],
                renderer,
                clipboard,
                shell,
                &viewports[i],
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
        let layouts = parts(layout);
        let shift = shift(layouts[0], viewport);
        let cursors = cursors(cursor, layouts[0], shift);
        let viewports = [*viewport - shift, *viewport];
        (0..2)
            .map(|i| {
                self.parts[i].as_widget().mouse_interaction(
                    &tree.children[i],
                    layouts[i],
                    cursors[i],
                    &viewports[i],
                    renderer,
                )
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
        let [left, rest] = parts(layout);
        let shift = shift(left, viewport);
        let [left_cursor, rest_cursor] = cursors(cursor, left, shift);
        self.parts[1].as_widget().draw(
            &tree.children[1],
            renderer,
            theme,
            style,
            rest,
            rest_cursor,
            viewport,
        );
        let Some(shown) = (left.bounds() + shift).intersection(viewport) else {
            return;
        };
        // A layer of its own: text would otherwise show through a background.
        renderer.with_layer(shown, |renderer| {
            renderer.with_translation(shift, |renderer| {
                self.parts[0].as_widget().draw(
                    &tree.children[0],
                    renderer,
                    theme,
                    style,
                    left,
                    left_cursor,
                    &(*viewport - shift),
                );
            });
            // A line, while there is something behind the left part.
            if shift.x > 0.0 {
                let line = Rectangle {
                    x: shown.x + shown.width - 1.0,
                    width: 1.0,
                    ..shown
                };
                renderer.fill_quad(
                    renderer::Quad {
                        bounds: line,
                        ..renderer::Quad::default()
                    },
                    theme.extended_palette().background.strong.color,
                );
            }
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
        self.parts[1].as_widget_mut().overlay(
            &mut tree.children[1],
            parts(layout)[1],
            renderer,
            viewport,
            translation,
        )
    }
}
