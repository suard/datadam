//! The icon of a database type: letters on a small coloured tile. Our own, as
//! the owners do not allow their logos in other apps without permission.

use iced::widget::{container, text};
use iced::{Background, Border, Color, Element};

use crate::ui::style;
use datadam_core::domain::DriverKind;

pub const WIDTH: f32 = 24.0;
const HEIGHT: f32 = 18.0;

pub fn driver_icon<'a, M: 'a>(kind: DriverKind) -> Element<'a, M> {
    let (letters, color) = look(kind);
    container(text(letters).size(style::size::SMALL).font(style::BOLD))
        .center_x(WIDTH)
        .center_y(HEIGHT)
        .style(move |_| container::Style {
            background: Some(Background::Color(color)),
            text_color: Some(Color::WHITE),
            border: Border::default().rounded(4),
            ..container::Style::default()
        })
        .into()
}

fn look(kind: DriverKind) -> (&'static str, Color) {
    match kind {
        DriverKind::MySql => ("My", iced::color!(0x0f766e)),
        DriverKind::MariaDb => ("Ma", iced::color!(0xb03a6b)),
        DriverKind::Postgres => ("Pg", iced::color!(0x8f5b0c)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_type_has_its_own_readable_icon() {
        let looks = DriverKind::ALL.map(look);
        for (i, (letters, color)) in looks.iter().enumerate() {
            assert!(color.relative_contrast(Color::WHITE) >= 4.5, "{letters}");
            for other in &looks[..i] {
                assert!(*letters != other.0 && *color != other.1, "{letters}");
            }
        }
    }
}
