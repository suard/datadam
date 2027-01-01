//! The windows about saving a query.

use iced::widget::{button, column, container, row, space, text, text_input};
use iced::{Alignment, Element, Fill};

use super::{NameWindow, SaveQuestion, SavedQueryMessage, query_name_id};
use crate::app::{App, Message};
use crate::ui::place::limited;
use crate::ui::question::{QUESTION_PADDING, question as window};
use crate::ui::{anim, focus, style};
use datadam_core::domain::Dialect;

const WIDTH: f32 = 480.0;
const ROOM: f32 = WIDTH - 2.0 * QUESTION_PADDING;
const LABEL: f32 = 56.0;

fn send(message: SavedQueryMessage) -> Message {
    Message::SavedQueries(message)
}

pub(super) fn title<'a>(title: String) -> iced::widget::Text<'a> {
    text(title).size(style::size::TITLE).font(style::BOLD)
}

/// What went wrong.
pub(super) fn failed<'a>(problem: &str, room: f32) -> iced::widget::Text<'a> {
    limited(problem, 6, room, style::size::BODY, style::SANS).style(style::error_text)
}

/// A name of the user, in at most two lines.
pub(super) fn named<'a>(s: &str, room: f32) -> iced::widget::Text<'a> {
    limited(s, 2, room, style::size::BODY, style::SANS)
}

/// Asks for the name of a query. When another query has it: whether that may go.
pub(crate) fn name_window<'a>(app: &'a App, naming: &'a NameWindow) -> Element<'a, Message> {
    if naming.taken.is_some() {
        return replace_name(app, naming);
    }
    let home = &naming.home;
    let none = match home.driver.dialect() {
        Dialect::MySql => "no database",
        Dialect::Postgres => "no schema",
    };
    let place = format!(
        "{} · {}",
        home.conn_name,
        home.database.as_deref().unwrap_or(none)
    );
    let busy = naming.is_saving();
    let label = |s| text(s).width(LABEL).style(style::weak_text);
    let input = text_input("Name of the query", &naming.name)
        .id(query_name_id())
        .on_input_maybe((!busy).then_some(|name| send(SavedQueryMessage::Name(name))));
    let problem = naming.refused.clone().or_else(|| naming.bad_name());
    let problem = problem.or_else(|| naming.problem.clone());
    let body = column![
        title("Save query".into()),
        row![label("Name"), input].align_y(Alignment::Center),
        row![label("For"), named(&place, ROOM - LABEL)],
        problem.map(|problem| failed(&problem, ROOM)),
    ]
    .spacing(10);
    let save = naming.can_save().then(|| send(SavedQueryMessage::SaveName));
    let label: Element<'a, Message> = match busy {
        true => row![anim::spinner(14.0, app.motion), text("Saving…")]
            .spacing(6)
            .align_y(Alignment::Center)
            .into(),
        false => text("Save").into(),
    };
    let cancel = (!busy).then(|| send(SavedQueryMessage::CancelName));
    let buttons = row![
        space().width(Fill),
        focus::button(
            button(label)
                .style(style::primary)
                .on_press_maybe(save.clone()),
            save.clone(),
        ),
        focus::button(
            button("Cancel")
                .style(style::secondary)
                .on_press_maybe(cancel.clone()),
            cancel,
        ),
    ]
    .spacing(8);
    focus::scope(window(app, body.into(), buttons.into(), WIDTH), save)
}

/// Another query of the connection has the name.
fn replace_name<'a>(app: &'a App, naming: &'a NameWindow) -> Element<'a, Message> {
    let body = column![
        title("Replace the saved query?".into()),
        named(
            &format!(
                "{} already has a saved query \"{}\".",
                naming.home.conn_name,
                naming.name.trim()
            ),
            ROOM
        ),
        text("Its text is replaced by that of this tab."),
    ]
    .spacing(10);
    let buttons = [("Replace", SavedQueryMessage::ReplaceName)];
    choices(app, body.into(), buttons, SavedQueryMessage::CancelName)
}

/// The query was changed or deleted since the tab got it.
pub(crate) fn question<'a>(app: &'a App, asked: &'a SaveQuestion) -> Element<'a, Message> {
    let new = ("Save as new…", SavedQueryMessage::SaveAsNew);
    let (heading, what) = match asked.gone {
        true => ("The saved query was deleted", "was deleted elsewhere."),
        false => (
            "Replace the saved query?",
            "was changed elsewhere since this tab opened or saved it.",
        ),
    };
    let body = column![
        title(heading.into()),
        named(&format!("\"{}\"", asked.name), ROOM).font(style::BOLD),
        text(what),
    ]
    .spacing(10);
    let cancel = SavedQueryMessage::CancelSave;
    if asked.gone {
        return choices(app, body.into(), [new], cancel);
    }
    let replace = ("Replace", SavedQueryMessage::Replace);
    choices(app, body.into(), [replace, new], cancel)
}

/// A question with these buttons, and one to cancel, which has the focus: Enter by
/// habit must not replace a query.
pub(super) fn choices<'a, const N: usize>(
    app: &'a App,
    body: Element<'a, Message>,
    buttons: [(&'a str, SavedQueryMessage); N],
    cancel: SavedQueryMessage,
) -> Element<'a, Message> {
    let mut line = row![space().width(Fill)].spacing(8);
    for (label, message) in buttons {
        let message = send(message);
        line = line.push(focus::button(
            button(label)
                .style(style::caution_button)
                .on_press(message.clone()),
            Some(message),
        ));
    }
    let cancel = send(cancel);
    line = line.push(focus::default_button(
        button("Cancel")
            .style(style::secondary)
            .on_press(cancel.clone()),
        cancel,
    ));
    let dialog = container(window(app, body, line.into(), WIDTH));
    focus::question(dialog, app.questions_asked)
}
