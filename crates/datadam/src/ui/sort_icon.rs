//! The button in a column header, with an icon that shows how the rows are
//! sorted. Drawn, as the triangles of a font differ in size and height.

use iced::mouse;
use iced::widget::button;
use iced::widget::canvas::{Canvas, Frame, Geometry, Path, Program};
use iced::widget::container;
use iced::{Element, Fill, Point, Rectangle, Renderer, Theme};

use crate::ui::anim::{self, Motion};
use crate::ui::style;

const TRIANGLE_WIDTH: f32 = 8.0;
const TRIANGLE_HEIGHT: f32 = 4.5;
/// Between the triangles.
const GAP: f32 = 2.5;
const SPINNER: f32 = 10.0;

/// A square button with sides of `size`. `descending` is `None` for a column
/// that is not sorted: both triangles.
pub fn sort_button<'a, M: Clone + 'a>(
    descending: Option<bool>,
    size: f32,
    on_press: M,
) -> Element<'a, M> {
    let icon = Canvas::new(SortIcon { descending })
        .width(Fill)
        .height(Fill);
    button(icon)
        .width(size)
        .height(size)
        .padding(0)
        .style(style::header_button)
        .on_press(on_press)
        .into()
}

/// What takes its place while the rows are being sorted, as large.
pub fn busy_icon<'a, M: 'a>(size: f32, motion: Motion) -> Element<'a, M> {
    container(anim::spinner(SPINNER, motion))
        .center(size)
        .into()
}

struct SortIcon {
    descending: Option<bool>,
}

impl<M> Program<M> for SortIcon {
    type State = ();

    fn draw(
        &self,
        _state: &(),
        renderer: &Renderer,
        theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        let center = frame.center();
        let color = match self.descending {
            None => style::weak_color(theme),
            Some(_) => theme.palette().primary,
        };
        // -1 is the upper one, for ascending.
        for (side, descending) in [(-1.0, false), (1.0, true)] {
            if self.descending.is_some_and(|d| d != descending) {
                continue;
            }
            // One triangle is in the middle, two are around it.
            let from_center = match self.descending {
                Some(_) => -TRIANGLE_HEIGHT / 2.0,
                None => GAP / 2.0,
            };
            let base = center.y + side * from_center;
            let triangle = Path::new(|b| {
                b.move_to(Point::new(center.x - TRIANGLE_WIDTH / 2.0, base));
                b.line_to(Point::new(center.x + TRIANGLE_WIDTH / 2.0, base));
                b.line_to(Point::new(center.x, base + side * TRIANGLE_HEIGHT));
                b.close();
            });
            frame.fill(&triangle, color);
        }
        vec![frame.into_geometry()]
    }
}
