//! Which connection, database and server something is on: the bar above every
//! tab, the text of a tab, and the line in the windows that change data.

use iced::widget::text::Wrapping;
use iced::widget::{button, container, responsive, row, space, text, tooltip};
use iced::{Alignment, Element, Fill, Font, Theme};

use crate::app::{Action, App, Message, SqlTab, Tab, TabKind};
use crate::ui::anim;
use crate::ui::driver_icon::{self, driver_icon};
use crate::ui::navigator::explained;
use crate::ui::style;
use crate::ui::text_width::{shorten, shorten_lines, text_width};
use crate::worker::SessionDatabase;
use datadam_core::domain::{ConnId, ConnectionConfig, ConnectionMode, Dialect, DriverKind};

const BAR_HEIGHT: f32 = 28.0;
const SIDE: f32 = 8.0;
const GAP: f32 = 8.0;
/// The least room between the path and the server.
const MIDDLE: f32 = 16.0;

/// A tab is not wider than this for its title and the connection's name.
const TITLE_WIDTH: f32 = 200.0;
const NAME_WIDTH: f32 = 120.0;

/// Where a tab is, from the saved settings of its connection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    pub driver: DriverKind,
    pub connection: String,
    /// The database, schema and table, as far as the tab is about one.
    pub path: Vec<String>,
    /// Empty when the name of the connection already has it.
    pub server: String,
    pub mode: ConnectionMode,
}

/// A connection as the windows that change data name it.
#[derive(Default)]
pub struct Named {
    name: String,
    /// The server, and the PostgreSQL database. `None` when the name says it
    /// all.
    server: Option<String>,
}

/// Where a run in an SQL tab goes when no database is chosen. PostgreSQL has
/// its database in the bar already.
fn session_place(config: &ConnectionConfig, tab: &SqlTab) -> Option<String> {
    if config.driver.dialect() != Dialect::MySql {
        return None;
    }
    let database = match &tab.session_database {
        SessionDatabase::FromSettings => config.default_schema().filter(|d| !d.is_empty()),
        SessionDatabase::In(database) => database.clone(),
        SessionDatabase::Unknown => return Some("database unknown".into()),
    };
    Some(database.unwrap_or_else(|| "no database".into()))
}

impl App {
    pub fn place(&self, tab: &Tab) -> Place {
        let config = self.config.get(tab.conn);
        let mut path: Vec<String> = config
            .and_then(|c| c.server_database())
            .map(str::to_string)
            .into_iter()
            .collect();
        match &tab.kind {
            TabKind::Sql(s) => {
                path.extend(s.database.clone().or_else(|| session_place(config?, s)));
            }
            TabKind::Data(d) => path.extend([d.database.clone(), d.table.clone()]),
            TabKind::Structure(s) => path.extend([s.database.clone(), s.table.clone()]),
            TabKind::Relations(r) => {
                // The row that it was opened from.
                let start = &r.graph.blocks()[0];
                path.extend([start.database.clone(), start.table.clone()]);
            }
        }
        Place {
            driver: config.map_or(DriverKind::MySql, |c| c.driver),
            connection: self.conn_name(tab.conn),
            path,
            server: config
                .filter(|c| c.has_name())
                .map(|c| c.address())
                .unwrap_or_default(),
            mode: self.mode(tab.conn),
        }
    }

    /// A tab outside the tab bar, where there can be tabs of several
    /// connections.
    pub fn tab_label(&self, tab: &Tab) -> String {
        format!("{} · {}", tab.title, self.conn_name(tab.conn))
    }

    pub(super) fn named(&self, conn: ConnId) -> Named {
        let server = self.config.get(conn).and_then(|c| {
            if c.has_name() {
                Some(c.server())
            } else {
                c.server_database().map(str::to_string)
            }
        });
        Named {
            name: self.conn_name(conn),
            server,
        }
    }
}

// ---------------------------------------------------------------------------
// The bar
// ---------------------------------------------------------------------------

/// The line above the content of a tab.
pub fn bar<'a>(app: &'a App, tab: &Tab) -> Element<'a, Message> {
    let place = app.place(tab);
    let look = match place.mode {
        ConnectionMode::Cautious => style::caution_box,
        ConnectionMode::Normal | ConnectionMode::ReadOnly => style::bar,
    };
    let content = responsive(move |size| bar_content(app, &place, size.width));
    container(content)
        .padding([0.0, SIDE])
        .width(Fill)
        .height(BAR_HEIGHT)
        .clip(true)
        .style(look)
        .into()
}

fn bar_content<'a>(app: &App, place: &Place, width: f32) -> Element<'a, Message> {
    const SIZE: f32 = style::size::BODY;
    const SMALL: f32 = style::size::SMALL;
    let name = one_line(&place.connection);
    let path: String = place.path.iter().map(|p| format!("› {p} ")).collect();
    let path = one_line(path.trim_end());
    let server = one_line(&place.server);
    let mode = mode_text(place.mode);

    let gap = |shown: bool| if shown { GAP } else { 0.0 };
    let mut room = width - driver_icon::WIDTH - GAP - MIDDLE;
    room -= gap(!path.is_empty());
    if let Some(mode) = mode {
        // Its mark can come from another font than the one it is measured in.
        room -= text_width(mode, SIZE, style::BOLD) + SIZE / 2.0 + gap(!server.is_empty());
    }
    let wanted = [
        text_width(&name, SIZE, style::BOLD),
        text_width(&path, SIZE, style::SANS),
        text_width(&server, SMALL, style::MONO),
    ];
    let rooms = share(room, wanted);
    let (name, name_cut) = shorten(&name, rooms[0], SIZE, style::BOLD);
    let (path, path_cut) = shorten(&path, rooms[1], SIZE, style::SANS);
    let (server, server_cut) = shorten(&server, rooms[2], SMALL, style::MONO);

    let mut content = row![driver_icon(place.driver), line(name, SIZE, style::BOLD)]
        .spacing(GAP)
        .align_y(Alignment::Center);
    if !path.is_empty() {
        content = content.push(line(path, SIZE, style::SANS));
    }
    // The spacing on both sides of it counts too.
    content = content.push(space().width(Fill));
    if !server.is_empty() {
        content = content.push(line(server, SMALL, style::MONO));
    }
    if let Some(mode) = mode {
        content = content.push(line(mode.to_string(), SIZE, style::BOLD));
    }
    let content = container(content).center_y(Fill);
    if name_cut || path_cut || server_cut {
        explained(app, content, full(place), tooltip::Position::Bottom)
    } else {
        content.into()
    }
}

/// Everything the bar has, not shortened.
fn full(place: &Place) -> String {
    let mut lines = vec![place.connection.clone()];
    if !place.path.is_empty() {
        lines.push(place.path.join(" › "));
    }
    if !place.server.is_empty() {
        lines.push(place.server.clone());
    }
    lines.extend(mode_text(place.mode).map(str::to_string));
    lines.join("\n")
}

fn mode_text(mode: ConnectionMode) -> Option<&'static str> {
    match mode {
        ConnectionMode::Normal => None,
        ConnectionMode::Cautious => Some("⚠ Cautious"),
        ConnectionMode::ReadOnly => Some("🔒 Read only"),
    }
}

/// Divides the room between the name, the path and the server. The path gives
/// way first, then the server, and the name last. A beginning of each stays
/// for as long as there is room for that.
fn share(room: f32, wanted: [f32; 3]) -> [f32; 3] {
    const NAME: usize = 0;
    const PATH: usize = 1;
    const SERVER: usize = 2;
    let mut rooms = wanted;
    let mut over = wanted.iter().sum::<f32>() - room;
    for (part, least) in [
        (PATH, 100.0),
        (SERVER, 70.0),
        (NAME, 70.0),
        (PATH, 0.0),
        (SERVER, 0.0),
    ] {
        let gives = over.min(rooms[part] - least).max(0.0);
        rooms[part] -= gives;
        over -= gives;
    }
    rooms
}

fn line<'a>(content: String, size: f32, font: Font) -> text::Text<'a> {
    text(content).size(size).font(font).wrapping(Wrapping::None)
}

/// A name with a line break in it would be cut in the height.
pub(super) fn one_line(s: &str) -> String {
    s.replace(|c: char| c.is_control(), " ")
}

// ---------------------------------------------------------------------------
// The tab bar
// ---------------------------------------------------------------------------

/// A tab in the tab bar.
pub fn tab_button<'a>(app: &'a App, tab: &'a Tab) -> Element<'a, Message> {
    let active = app.active_tab == Some(tab.id);
    let driver = app.config.get(tab.conn).map(|c| driver_icon(c.driver));
    let mut label = row![driver].spacing(6).align_y(Alignment::Center);
    // A spinner while the tab waits for the database, and a dot for results
    // that arrived while the tab was in the background.
    if tab.kind.is_busy() {
        label = label.push(anim::spinner(12.0, app.motion));
    } else if tab.unseen {
        let pulse = app.motion.pulse(1200);
        label = label.push(
            text("●")
                .size(style::size::SMALL)
                .style(move |t| style::faded(style::success_text(t), 0.5 + 0.5 * pulse)),
        );
    }
    let size = style::size::BODY;
    let title = one_line(&tab.title);
    let name = one_line(&format!("· {}", app.conn_name(tab.conn)));
    let (title, _) = shorten(&title, TITLE_WIDTH, size, style::SANS);
    let (name, _) = shorten(&name, NAME_WIDTH, size, style::SANS);
    label = label
        .push(line(title, size, style::SANS))
        .push(line(name, size, style::SANS).style(style::tab_name(active)));
    label = match app.mode(tab.conn) {
        ConnectionMode::ReadOnly => label.push(text("🔒").size(style::size::SMALL)),
        ConnectionMode::Cautious => label.push(
            text("⚠")
                .size(style::size::SMALL)
                .style(style::caution_text),
        ),
        ConnectionMode::Normal => label,
    };
    // The close button sits inside the tab.
    let close = button(text("✕").size(style::size::SMALL))
        .style(style::flat)
        .padding([1, 4])
        .on_press(Message::Do(Action::CloseTab(tab.id)));
    let label = button(label.push(close))
        .style(style::tab(active))
        .padding(iced::Padding::from([4, 6]).left(10))
        .on_press(Message::Do(Action::ActivateTab(tab.id)));
    // Always there: a tab has no room for the server.
    explained(app, label, tab_tip(app, tab), tooltip::Position::Bottom)
}

fn tab_tip(app: &App, tab: &Tab) -> String {
    // The title of a tab with relations is cut.
    let title = match &tab.kind {
        TabKind::Relations(r) => r.graph.title(),
        _ => &tab.title,
    };
    let named = app.named(tab.conn);
    let mut tip = format!("{title} · {}", named.name);
    if let Some(server) = named.server {
        tip += &format!("\n{server}");
    }
    tip
}

// ---------------------------------------------------------------------------
// The windows that change data
// ---------------------------------------------------------------------------

/// The lines that one name can take in a window.
const LINES: usize = 2;

/// "`before` **name** (server)`end`" within a width of `room`: in a small
/// window the buttons have to stay in view, so long names are shortened.
pub(super) fn on_connection<'a, M: 'a>(
    before: Vec<text::Text<'a>>,
    named: Named,
    end: &str,
    room: f32,
) -> Element<'a, M> {
    let size = style::size::BODY;
    let short = |s: &str, font| shorten_lines(&one_line(s), LINES, room, size, font).0;
    let mut name = short(&named.name, style::BOLD);
    let server = named.server.map(|server| {
        let server = short(&server, style::SANS);
        breaking(format!("({server}){end}"))
    });
    if server.is_none() {
        name += end;
    }
    row(before.into_iter().map(Element::from))
        .push(breaking(name).font(style::BOLD))
        .push(server)
        .spacing(4)
        .align_y(Alignment::Center)
        .wrap()
        .into()
}

/// A text of the user in a window: at most this many lines, also when it is
/// one very long word.
pub(super) fn limited<'a>(
    s: &str,
    lines: usize,
    room: f32,
    size: f32,
    font: Font,
) -> text::Text<'a, Theme> {
    let (shown, _) = shorten_lines(&one_line(s), lines, room, size, font);
    breaking(shown).size(size).font(font)
}

fn breaking<'a>(content: String) -> text::Text<'a, Theme> {
    text(content).wrapping(Wrapping::WordOrGlyph)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_path_gives_way_first_and_the_name_last() {
        let wanted = [200.0, 300.0, 150.0];
        assert_eq!(share(900.0, wanted), wanted);
        assert_eq!(share(650.0, wanted), wanted);
        assert_eq!(share(500.0, wanted), [200.0, 150.0, 150.0]);
        assert_eq!(share(400.0, wanted), [200.0, 100.0, 100.0]);
        assert_eq!(share(300.0, wanted), [130.0, 100.0, 70.0]);
        assert_eq!(share(100.0, wanted), [70.0, 0.0, 30.0]);
        assert_eq!(share(10.0, wanted)[0], 70.0);
        // A short one never gets more than it needs.
        assert_eq!(share(100.0, [40.0, 30.0, 90.0]), [40.0, 0.0, 60.0]);
    }

    #[test]
    fn the_tooltip_has_everything_in_full() {
        let place = Place {
            driver: DriverKind::Postgres,
            connection: "Bob-db".into(),
            path: vec!["shop".into(), "public".into(), "klant".into()],
            server: "db.example.com:5432".into(),
            mode: ConnectionMode::Cautious,
        };
        let all = "Bob-db\nshop › public › klant\ndb.example.com:5432\n⚠ Cautious";
        assert_eq!(full(&place), all);
    }
}
