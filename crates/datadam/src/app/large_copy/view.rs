//! The question itself.

use iced::widget::{button, column, row, space, text};
use iced::{Element, Fill};

use crate::app::{App, LargeCopy, LargeCopyMessage, Message};
use crate::ui::question::{on_table, question};
use crate::ui::{focus, format, style};

/// Asks before all rows of a very large table go to the clipboard.
pub(crate) fn view<'a>(app: &'a App, asked: &LargeCopy) -> Element<'a, Message> {
    const WIDTH: f32 = 560.0;
    let rows = format::thousands(asked.rows);
    let rows = match asked.filtered {
        true => format!("Up to about {rows} rows of"),
        false => format!("About {rows} rows of"),
    };
    let sentence = app
        .tab(asked.tab)
        .map(|tab| on_table(app, tab, vec![text(rows)], WIDTH));
    let body = column![
        text("Copy all rows?")
            .size(style::size::TITLE)
            .font(style::BOLD),
        sentence,
        text(
            "They all go through the memory of this computer to the clipboard. \
             Export… to a file is lighter."
        ),
    ]
    .spacing(10);
    let buttons = row![
        space().width(Fill),
        focus::button(
            button("Copy all")
                .style(style::primary)
                .on_press(Message::LargeCopy(LargeCopyMessage::Confirm)),
            Some(Message::LargeCopy(LargeCopyMessage::Confirm)),
        ),
        // Enter by habit must not fill the memory.
        focus::default_button(
            button("Cancel")
                .style(style::secondary)
                .on_press(Message::LargeCopy(LargeCopyMessage::Cancel)),
            Message::LargeCopy(LargeCopyMessage::Cancel),
        ),
    ]
    .spacing(8);
    let dialog = question(app, body.into(), buttons.into(), WIDTH);
    focus::question(dialog, app.questions_asked)
}
