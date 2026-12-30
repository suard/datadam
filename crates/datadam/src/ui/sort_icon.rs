//! The icon in a column header that shows how the rows are sorted. Drawn, as
//! the triangles of a font differ in size and height.

use iced::mouse;
use iced::widget::canvas::{Canvas, Frame, Geometry, Path, Program};
use iced::widget::container;
use iced::{Element, Point, Rectangle, Renderer, Theme};

use crate::ui::anim::{self, Motion};
use crate::ui::style;

pub const WIDTH: f32 = 10.0;
const HEIGHT: f32 = 18.0;
const TRIANGLE_WIDTH: f32 = 8.0;
const TRIANGLE_HEIGHT: f32 = 4.5;
/// Between the triangles.
const GAP: f32 = 2.5;

/// `descending` is `None` for a column that is not sorted: both triangles.
pub fn sort_icon<'a, M: 'a>(descending: Option<bool>) -> Element<'a, M> {
    Canvas::new(SortIcon { descending })
        .width(WIDTH)
        .height(HEIGHT)
        .into()
}

/// What takes its place while the rows are being sorted.
pub fn busy_icon<'a, M: 'a>(motion: Motion) -> Element<'a, M> {
    container(anim::spinner(WIDTH, motion))
        .center_y(HEIGHT)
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
            let base = center.y + side * GAP / 2.0;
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
