//! Contents of the editor tabs: SQL editor, data viewer and structure.

mod data;
mod result;
mod sql;
mod structure;

use iced::widget::{button, center, column, container, row, space, text};
use iced::{Alignment, Element};

use crate::app::{Action, App, ConnState, Message, Tab, TabKind, loaded_before};
use crate::ui::anim::{self, Motion};
use crate::ui::driver_icon::driver_icon_on_primary;
use crate::ui::place::one_line;
use crate::ui::text_width::shorten_middle;
use crate::ui::{row_graph, style};
use crate::worker::TabId;
use datadam_core::domain::DriverKind;

pub use data::data_fields;
use data::data_tab;
pub use sql::editor_id;
use sql::sql_tab;
pub(super) use sql::{completion_key, undo_key, with_suggestions};
use structure::structure_tab;

pub fn welcome<'a>(no_connections: bool) -> Element<'a, Message> {
    let mut content = column![
        text("Datadam").size(style::size::DISPLAY).font(style::BOLD),
        text("Database tool for MySQL, MariaDB and PostgreSQL").style(style::weak_text),
        space().height(20),
    ]
    .spacing(4)
    .align_x(Alignment::Center);

    if no_connections {
        content = content.push(
            row(DriverKind::ALL.into_iter().map(|kind| {
                let label = text(format!("New {} connection", kind.label()));
                let label = row![driver_icon_on_primary(kind), label].spacing(8);
                button(label.align_y(Alignment::Center))
                    .style(style::primary)
                    .on_press(Message::Do(Action::NewConnection(kind)))
                    .into()
            }))
            .spacing(10)
            // In a small window they do not fit next to each other.
            .wrap()
            .align_x(Alignment::Center),
        );
    } else {
        content = content.extend([
            text("Expand a connection on the left to connect.").into(),
            text("Double-click a table to view its data,").into(),
            text("or right-click for a SQL editor or its structure.").into(),
        ]);
    }
    center(content).into()
}

pub fn view<'a>(app: &'a App, tab: &'a Tab, conn: Option<&'a ConnState>) -> Element<'a, Message> {
    match &tab.kind {
        TabKind::Sql(t) => sql_tab(app, tab.id, app.dialect(tab.conn), t, conn),
        TabKind::Data(t) => data_tab(app, tab.id, t),
        TabKind::Relations(t) => column![
            above(outdated_line(app, tab.id, loaded_before)),
            row_graph::view(app, tab.id, tab.conn, t)
        ]
        .into(),
        TabKind::Structure(t) => structure_tab(app, tab.id, tab.conn, t),
    }
}

/// A button label with a spinner in front while `busy`.
fn busy_label<'a>(
    busy: bool,
    idle: &'a str,
    working: &'a str,
    motion: Motion,
) -> Element<'a, Message> {
    if busy {
        row![anim::spinner(14.0, motion), text(working)]
            .spacing(6)
            .align_y(Alignment::Center)
            .into()
    } else {
        text(idle).into()
    }
}

/// The most room for the connection's name in the line about old rows.
const OLD_NAME: f32 = 120.0;

/// Says that the rows are from before other settings, on a line of its own:
/// next to the filters or the toolbar there is no room to read it. `say` makes
/// the text from the name of the connection.
fn outdated_line<'a>(
    app: &App,
    id: TabId,
    say: fn(&str) -> String,
) -> Option<Element<'a, Message>> {
    let conn = app.tab(id).filter(|_| app.rows_outdated(id))?.conn;
    let size = style::size::SMALL;
    let name = one_line(&app.conn_name(conn));
    let (name, _) = shorten_middle(&name, 1, OLD_NAME, size, style::SANS);
    Some(
        text(say(&name))
            .size(size)
            .style(style::caution_text)
            .into(),
    )
}

/// The place of that line. It is there without one too: what is below it would
/// lose its scrolling when the line comes.
fn above(line: Option<Element<'_, Message>>) -> Element<'_, Message> {
    match line {
        Some(line) => container(line)
            .padding(iced::Padding::ZERO.bottom(4))
            .into(),
        None => space().into(),
    }
}
