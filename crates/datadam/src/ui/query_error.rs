//! An error of a query: what went wrong, the SQL with the mistake marked, and
//! a tip.

use iced::widget::{button, column, container, row, space, text};
use iced::{Alignment, Element, Fill};

use datadam_core::domain::failure::{Failure, Piece};
use datadam_core::domain::sql::TokenKind;
use datadam_core::domain::text::cut_short;

use crate::app::Message;
use crate::ui::{highlight, style};

/// More than this of one text of the server is not drawn. Copy gives all of it.
const SHOWN_CHARS: usize = 4_000;

/// `flash` (1 → 0) makes it glow at first.
pub fn view(failure: &Failure, flash: f32) -> Element<'_, Message> {
    let shown = |text| cut_short(text, SHOWN_CHARS);
    let e = &failure.explained;
    let code = failure.said.code.as_ref().map(|code| {
        text(format!("Error {code}"))
            .size(style::size::SMALL)
            .style(style::weak_text)
    });
    let copy = button(text("Copy").size(style::size::SMALL))
        .style(style::secondary)
        .padding([2, 8])
        // Made at the click: it can be long, and this is drawn every frame.
        .on_press_with(|| Message::Copy(failure.full_text(), "Error".into()));
    let title = row![
        text("✖").style(style::error_text),
        text(e.title)
            .size(style::size::HEADING)
            .font(style::BOLD)
            .style(style::error_text),
        space().width(Fill),
        code,
        copy,
    ]
    .spacing(8)
    .align_y(Alignment::Center);
    let snippet = e.place.as_ref().map(|_| {
        container(column(failure.lines.iter().map(|pieces| line(pieces))).spacing(2))
            .padding([8, 10])
            .width(Fill)
            .style(style::code_box)
    });
    let tip = e.tip.as_ref().map(|tip| {
        row![
            text("Tip").font(style::BOLD).style(style::accent_text),
            text(shown(tip)).width(Fill)
        ]
        .spacing(8)
    });
    // The server's message and its detail are one text; each is cut on its own.
    let message = &failure.said.message;
    let detail = e.text.strip_prefix(message.as_str());
    let said = match detail.and_then(|rest| rest.strip_prefix('\n')) {
        Some(detail) => format!("{}\n{}", shown(message), shown(detail)).into(),
        None => shown(&e.text),
    };
    container(column![title, text(said), snippet, tip].spacing(8))
        .padding(12)
        .width(Fill)
        .style(style::error_box(flash))
        .into()
}

/// A long line goes on below, between two pieces.
fn line(pieces: &[Piece]) -> Element<'_, Message> {
    row(pieces.iter().map(|piece| {
        let kind = piece.kind;
        let font = match kind {
            TokenKind::Comment => style::MONO_ITALIC,
            _ => style::MONO,
        };
        let label = text(piece.text.as_str()).font(font);
        if piece.marked {
            container(label).style(style::mistake).into()
        } else {
            label
                .style(move |theme| text::Style {
                    color: highlight::format(&kind, theme).color,
                })
                .into()
        }
    }))
    .wrap()
    .into()
}
