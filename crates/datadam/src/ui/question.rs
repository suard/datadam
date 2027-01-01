//! What the questions that wait for an answer have in common.

use iced::widget::{column, container, scrollable, text};
use iced::{Element, Fill};

use super::style;
use crate::app::{App, Message};

pub(super) const QUESTION_PADDING: f32 = 16.0;

/// A question before data changes. What does not fit in the window scrolls, so
/// the buttons are always in view.
pub(super) fn question<'a>(
    app: &App,
    body: Element<'a, Message>,
    buttons: Element<'a, Message>,
    width: f32,
) -> Element<'a, Message> {
    // The buttons, the space around them and some of the window around it.
    const BUTTONS: f32 = 100.0;
    let window = app.pointer.bounds().height;
    let body = container(scrollable(body).spacing(8)).max_height((window - BUTTONS).max(BUTTONS));
    container(column![body, buttons].spacing(10))
        .padding(QUESTION_PADDING)
        .width(width)
        .style(style::popup)
        .into()
}

/// An orange "you are about to change data" note.
pub(super) fn caution_note<'a, M: 'a>(message: String) -> Element<'a, M> {
    container(text(format!("⚠ {message}")))
        .padding(8)
        .width(Fill)
        .style(style::caution_box)
        .into()
}
