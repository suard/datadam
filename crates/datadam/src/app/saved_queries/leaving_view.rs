//! The questions about saved queries before something closes.

use iced::widget::{button, column, container, row, space, text};
use iced::{Element, Fill, Theme};

use super::SavedQueryMessage;
use super::leaving::LeaveQuestion;
use crate::app::{App, Message, PendingDiscard, TabId};
use crate::ui::format;
use crate::ui::place::limited;
use crate::ui::question::{QUESTION_PADDING, question as window};
use crate::ui::{focus, style};

const WIDTH: f32 = 520.0;
const ROOM: f32 = WIDTH - 2.0 * QUESTION_PADDING;
/// How many tabs it names.
const SHOWN: usize = 8;

type Style = fn(&Theme, button::Status) -> button::Style;

pub(crate) fn leave_question<'a>(app: &'a App, asked: &LeaveQuestion) -> Element<'a, Message> {
    match asked {
        LeaveQuestion::Keep { conn, count } => {
            let count = match count {
                1 => "1 saved query".to_string(),
                n => format!("{} saved queries", format::thousands(*n as u64)),
            };
            let body = column![
                line("Delete the connection?", 1, style::size::TITLE),
                line(
                    &format!("{} has {count}.", app.conn_name(*conn)),
                    3,
                    style::size::BODY
                ),
                text("What you keep stays in the list, and can be opened on another connection.")
                    .style(style::weak_text),
            ]
            .spacing(10);
            let buttons = row![
                space().width(Fill),
                // What is the default loses nothing.
                by_default("Keep", SavedQueryMessage::KeepQueries, style::primary),
                choice(
                    "Delete too",
                    Some(SavedQueryMessage::DeleteQueries),
                    style::danger
                ),
                choice(
                    "Cancel",
                    Some(SavedQueryMessage::CancelLeaving),
                    style::secondary
                ),
            ]
            .spacing(8);
            show(app, body.into(), buttons.into())
        }
        LeaveQuestion::Unsaved {
            what,
            tabs,
            refused,
        } => unsaved(app, *what, tabs, refused.as_deref()),
    }
}

fn unsaved<'a>(
    app: &'a App,
    what: PendingDiscard,
    tabs: &[TabId],
    refused: Option<&str>,
) -> Element<'a, Message> {
    let heading = match tabs {
        [tab] => {
            let name = app.tab(*tab).map_or("", |tab| &tab.title);
            format!("Save the changes to \"{name}\"?")
        }
        tabs => format!("Save the changes to {} saved queries?", tabs.len()),
    };
    let names = (tabs.len() > 1).then(|| {
        let mut list = column![].spacing(4);
        for tab in tabs.iter().take(SHOWN).filter_map(|id| app.tab(*id)) {
            let label = app.tab_label(tab);
            let room = ROOM - 16.0;
            list = list.push(limited(&label, 1, room, style::size::SMALL, style::SANS));
        }
        let more = tabs.len().saturating_sub(SHOWN);
        let more = (more > 0).then(|| {
            text(format!("… and {more} more"))
                .size(style::size::SMALL)
                .style(style::weak_text)
        });
        container(list.push(more))
            .padding(8)
            .width(Fill)
            .style(style::pane)
    });
    let then = match what {
        PendingDiscard::Quit => Some("Then Datadam quits.".to_string()),
        PendingDiscard::Restart => Some("Then Datadam restarts.".to_string()),
        PendingDiscard::Delete(conn) => Some(format!(
            "Then the connection {} is deleted, and its tabs are closed.",
            app.conn_name(conn)
        )),
        _ => None,
    };
    let body = column![
        line(&heading, 3, style::size::TITLE),
        names,
        then.map(|then| line(&then, 3, style::size::BODY)),
        refused.map(|why| line(why, 6, style::size::BODY).style(style::error_text)),
    ]
    .spacing(10);
    let can_save = |message| refused.is_none().then_some(message);
    let save = if tabs.len() > 1 { "Save all" } else { "Save" };
    let as_new = matches!(what, PendingDiscard::CloseTab(_)).then(|| {
        let message = can_save(SavedQueryMessage::SaveNewAndClose);
        choice("Save as new…", message, style::secondary)
    });
    let buttons = row![
        space().width(Fill),
        choice(
            save,
            can_save(SavedQueryMessage::SaveAndClose),
            style::primary
        ),
        as_new,
        choice(
            "Don't save",
            Some(SavedQueryMessage::DontSave),
            style::caution_button
        ),
        // Enter by habit must not lose work, nor write over what is saved.
        by_default("Cancel", SavedQueryMessage::CancelLeaving, style::secondary),
    ]
    .spacing(8);
    show(app, body.into(), buttons.into())
}

fn line<'a>(s: &str, lines: usize, size: f32) -> iced::widget::Text<'a> {
    let font = match size {
        style::size::TITLE => style::BOLD,
        _ => style::SANS,
    };
    limited(s, lines, ROOM, size, font)
}

/// A button. Without a message it is off.
fn choice<'a>(
    label: &'a str,
    message: Option<SavedQueryMessage>,
    style: Style,
) -> Element<'a, Message> {
    let message = message.map(Message::SavedQueries);
    let button = button(label).style(style).on_press_maybe(message.clone());
    focus::button(button, message)
}

/// The one that has the focus.
fn by_default<'a>(
    label: &'a str,
    message: SavedQueryMessage,
    style: Style,
) -> Element<'a, Message> {
    let message = Message::SavedQueries(message);
    let button = button(label).style(style).on_press(message.clone());
    focus::default_button(button, message)
}

fn show<'a>(
    app: &'a App,
    body: Element<'a, Message>,
    buttons: Element<'a, Message>,
) -> Element<'a, Message> {
    focus::question(window(app, body, buttons, WIDTH), app.questions_asked)
}
