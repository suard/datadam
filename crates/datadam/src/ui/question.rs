//! What the questions that wait for an answer have in common.

use iced::widget::{Text, column, container, scrollable, text};
use iced::{Element, Fill};

use super::{place, style};
use crate::app::{App, Message, Tab, TabKind};

pub(super) const QUESTION_PADDING: f32 = 16.0;

/// A question before data changes. What does not fit in the window scrolls, so
/// the buttons are always in view.
pub(crate) fn question<'a>(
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

/// "`before` database.table on **name** (server)." in a question that is this
/// wide. In parts, so that a long one does not take the room of the others.
pub(crate) fn on_table<'a>(
    app: &App,
    tab: &Tab,
    mut before: Vec<Text<'a>>,
    width: f32,
) -> Element<'a, Message> {
    let table = match &tab.kind {
        TabKind::Data(d) => format!("{}.{}", d.database, d.table),
        _ => String::new(),
    };
    let room = width - 2.0 * QUESTION_PADDING;
    before.push(place::limited(
        &table,
        2,
        room,
        style::size::BODY,
        style::SANS,
    ));
    before.push(text("on"));
    place::on_connection(before, app.named(tab.conn), ".", room)
}

/// An orange "you are about to change data" note.
pub(super) fn caution_note<'a, M: 'a>(message: String) -> Element<'a, M> {
    container(text(format!("⚠ {message}")))
        .padding(8)
        .width(Fill)
        .style(style::caution_box)
        .into()
}
