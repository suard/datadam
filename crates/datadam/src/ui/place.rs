//! Which connection, database and server something is on: the bar above every
//! tab, the text of a tab, and the line in the windows that change data.

use std::borrow::Cow;
use std::cell::Cell;
use std::rc::Rc;

use iced::widget::text::Wrapping;
use iced::widget::{button, container, responsive, row, space, text};
use iced::{Alignment, Element, Fill, Font, Theme};

use crate::app::{Action, App, Message, PendingRun, SqlTab, Tab, TabKind};
use crate::ui::anim;
use crate::ui::driver_icon::{self, driver_icon};
use crate::ui::style;
use crate::ui::text_width::{SHAPED, port, shorten, shorten_lines, shorten_middle, text_width};
use crate::ui::tip::{Side, Tip};
use crate::worker::SessionDatabase;
use datadam_core::domain::{ConnId, ConnectionConfig, ConnectionMode, Dialect, DriverKind};

const BAR_HEIGHT: f32 = 28.0;
const SIDE: f32 = 8.0;
const GAP: f32 = 8.0;
/// The least room between the path and the server.
const MIDDLE: f32 = 16.0;
/// The name is not shorter than this while something else can give way.
const NAME_LEAST: f32 = 70.0;
/// With less room than this the path would be little more than dots.
const SEEN: f32 = 36.0;
/// And the name, of which both ends have to be seen.
const NAME_SEEN: f32 = 48.0;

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

/// Where a run in an SQL tab goes when no database is chosen.
enum SessionPlace {
    In(String),
    NoDatabase,
    Unknown,
}

/// `None` for PostgreSQL, which has its database with the server.
fn session_place(config: &ConnectionConfig, tab: &SqlTab) -> Option<SessionPlace> {
    if config.driver.dialect() != Dialect::MySql {
        return None;
    }
    let database = match &tab.session_database {
        SessionDatabase::FromSettings => config.default_schema().filter(|d| !d.is_empty()),
        SessionDatabase::In(database) => database.clone(),
        SessionDatabase::Unknown => return Some(SessionPlace::Unknown),
    };
    Some(database.map_or(SessionPlace::NoDatabase, SessionPlace::In))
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
                let session = || {
                    Some(match session_place(config?, s)? {
                        SessionPlace::In(database) => database,
                        SessionPlace::NoDatabase => "no database".into(),
                        SessionPlace::Unknown => "database unknown".into(),
                    })
                };
                path.extend(s.database.clone().or_else(session));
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

    /// The title of a tab in the tab bar: a table has its database only when a
    /// table from another one is open that would have the same title. That can
    /// be another table too, as a long name is cut.
    fn bar_title<'a>(&self, tab: &'a Tab) -> Cow<'a, str> {
        let Some((database, table)) = tab.kind.table() else {
            return Cow::Borrowed(&tab.title);
        };
        let sign = match &tab.kind {
            TabKind::Structure(_) => "⚙ ",
            _ => "",
        };
        let bare = format!("{sign}{table}");
        let (shown, cut) = shorten(
            &one_line(&bare),
            TITLE_WIDTH,
            style::size::BODY,
            style::SANS,
        );
        // What is left of the name of the table, when it is cut.
        let start = shown.strip_prefix(sign).and_then(|s| s.strip_suffix('…'));
        let start = start.filter(|_| cut);
        let looks_the_same = |(d, t): (&str, &str)| {
            d != database && (t == table || start.is_some_and(|s| one_line(t).starts_with(s)))
        };
        if self
            .tabs
            .iter()
            .filter_map(|t| t.kind.table())
            .any(looks_the_same)
        {
            return Cow::Borrowed(&tab.title);
        }
        Cow::Owned(bare)
    }

    /// A tab outside the tab bar, where there can be tabs of several
    /// connections.
    pub fn tab_label(&self, tab: &Tab) -> String {
        self.label(&tab.title, tab.conn)
    }

    /// The same for what is or was in a tab with this title.
    pub(crate) fn label(&self, title: &str, conn: ConnId) -> String {
        let mut label = format!("{title} · {}", self.conn_name(conn));
        // Without a name nothing else tells two databases on one server apart.
        if let Some(config) = self.config.get(conn).filter(|c| !c.has_name())
            && let Some(database) = config.server_database()
        {
            label += &format!(" ({database})");
        }
        label
    }

    /// Where a run goes that waits for an answer, as the bar has it. The name
    /// of the connection follows.
    pub(super) fn run_target(&self, run: &PendingRun) -> String {
        if let Some(chosen) = &run.database {
            return match self.dialect(run.conn) {
                Dialect::MySql => format!("Database {chosen} on"),
                Dialect::Postgres => format!("Schema {chosen} on"),
            };
        }
        let session = self.config.get(run.conn).and_then(|config| {
            let TabKind::Sql(tab) = &self.tab(run.tab)?.kind else {
                return None;
            };
            session_place(config, tab)
        });
        match session {
            Some(SessionPlace::In(database)) => format!("Database {database} on"),
            Some(SessionPlace::NoDatabase) => "No database on".into(),
            Some(SessionPlace::Unknown) => "Database unknown on".into(),
            None => "On".into(),
        }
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
    let mut path = one_line(path.trim_end());
    let mut server = one_line(&place.server);
    let mode = mode_text(place.mode);
    // Its mark can come from another font than the one it is measured in.
    let mode_width = mode.map(|m| text_width(m, SIZE, style::BOLD) + SIZE / 2.0);
    let name_width = text_width(&name, SIZE, style::BOLD);

    // Of the server at least the port stays: two of them can be on one
    // computer.
    let port = text_width(&format!("…{}", port(&server)), SMALL, style::MONO);
    let server_least = port * SHAPED + 0.1;

    // What has only room for some dots is left out, so that the name and the
    // mode get it: first the path, then the icon, and the server only when the
    // name could not be told from another one anymore.
    let mut icon = true;
    let mut left_out = false;
    let rooms = loop {
        let mut room = width - MIDDLE;
        let gap = |shown: bool| if shown { GAP } else { 0.0 };
        room -= if icon { driver_icon::WIDTH + GAP } else { 0.0 };
        room -= gap(!path.is_empty());
        room -= mode_width.map_or(0.0, |width| width + gap(!server.is_empty()));
        let path_width = text_width(&path, SIZE, style::SANS);
        let server_width = text_width(&server, SMALL, style::MONO);
        let rooms = share(room, [name_width, path_width, server_width], server_least);
        if rooms[1] < path_width.min(SEEN) {
            path.clear();
            left_out = true;
        } else if icon && rooms[0] < name_width.min(NAME_LEAST) {
            icon = false;
        } else if !server.is_empty() && rooms[0] < name_width.min(NAME_SEEN) {
            server.clear();
            left_out = true;
        } else {
            break rooms;
        }
    };
    let (name, name_cut) = shorten_middle(&name, 1, rooms[0], SIZE, style::BOLD);
    let (path, path_cut) = shorten(&path, rooms[1], SIZE, style::SANS);
    let (server, server_cut) = shorten_middle(&server, 1, rooms[2], SMALL, style::MONO);

    let icon = icon.then(|| driver_icon(place.driver));
    let mut content = row![]
        .push(icon)
        .push(line(name, SIZE, style::BOLD))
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
    if name_cut || path_cut || server_cut || left_out {
        app.pane_tips()
            .hint(content, Tip::titled(&full(place)), Side::Below)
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

pub(crate) fn mode_sign(mode: ConnectionMode) -> Option<text::Text<'static>> {
    match mode {
        ConnectionMode::ReadOnly => Some(text("🔒").size(style::size::SMALL)),
        ConnectionMode::Cautious => Some(
            text("⚠")
                .size(style::size::SMALL)
                .style(style::caution_text),
        ),
        ConnectionMode::Normal => None,
    }
}

fn mode_text(mode: ConnectionMode) -> Option<&'static str> {
    match mode {
        ConnectionMode::Normal => None,
        ConnectionMode::Cautious => Some("⚠ Cautious"),
        ConnectionMode::ReadOnly => Some("🔒 Read only"),
    }
}

/// Divides the room between the name, the path and the server. The path gives
/// way first, then the server, and the name last. A part of each stays for as
/// long as there is room for that, and of the server always `server_least`.
fn share(room: f32, wanted: [f32; 3], server_least: f32) -> [f32; 3] {
    const NAME: usize = 0;
    const PATH: usize = 1;
    const SERVER: usize = 2;
    let mut rooms = wanted;
    let mut over = wanted.iter().sum::<f32>() - room;
    for (part, least) in [
        (PATH, 100.0),
        (SERVER, server_least.max(70.0)),
        (NAME, NAME_LEAST),
        (PATH, 0.0),
        (SERVER, server_least),
        (NAME, 0.0),
    ] {
        let gives = over.min(rooms[part] - least).max(0.0);
        rooms[part] -= gives;
        over -= gives;
    }
    rooms
}

pub(crate) fn line<'a>(content: String, size: f32, font: Font) -> text::Text<'a> {
    text(content).size(size).font(font).wrapping(Wrapping::None)
}

/// A name with a line break in it would be cut in the height.
pub(crate) fn one_line(s: &str) -> String {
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
    let now = app.motion.now;
    let reads = matches!(&tab.kind, TabKind::Sql(s) if s.analysis_takes_long(now));
    if tab.kind.shows_busy(now) || reads {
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
    let title = one_line(&app.bar_title(tab));
    let name = one_line(&format!("· {}", app.conn_name(tab.conn)));
    let (title, _) = shorten(&title, TITLE_WIDTH, size, style::SANS);
    let (name, _) = shorten_middle(&name, 1, NAME_WIDTH, size, style::SANS);
    label = label
        .push(line(title, size, style::SANS))
        .push(unsaved(tab).then(|| text("•").size(size)))
        .push(line(name, size, style::SANS).style(style::tab_name(active)));
    label = label.push(mode_sign(app.mode(tab.conn)));
    // The close button sits inside the tab.
    // The style of the tab, which is drawn first, tells whether the mouse is
    // over it.
    let lit = Rc::new(Cell::new(active));
    let tab_lit = lit.clone();
    let close = button(text("✕").size(style::size::SMALL))
        .style(move |theme, status| style::tab_close(active, lit.get())(theme, status))
        .padding([1, 4])
        .on_press(Message::Do(Action::CloseTab(tab.id)));
    let label = button(label.push(close))
        .style(move |theme, status| {
            tab_lit.set(active || status != button::Status::Active);
            style::tab(active)(theme, status)
        })
        .padding(iced::Padding::from([4, 6]).left(10))
        .on_press(Message::Do(Action::ActivateTab(tab.id)));
    // Always there: a tab has no room for the server.
    app.pane_tips()
        .hint(label, Tip::titled(&tab_tip(app, tab)), Side::Below)
}

/// It has a saved query that is different now.
fn unsaved(tab: &Tab) -> bool {
    matches!(&tab.kind, TabKind::Sql(s) if s.has_unsaved_query())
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
    if unsaved(tab) {
        tip += "\nChanged since it was saved";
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
    let short = |s: &str, font| {
        let room = room - text_width("().", size, font);
        shorten_middle(&one_line(s), LINES, room, size, font).0
    };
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
pub(crate) fn limited<'a>(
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
        let share = |room, wanted| share(room, wanted, 50.0);
        assert_eq!(share(900.0, wanted), wanted);
        assert_eq!(share(650.0, wanted), wanted);
        assert_eq!(share(500.0, wanted), [200.0, 150.0, 150.0]);
        assert_eq!(share(400.0, wanted), [200.0, 100.0, 100.0]);
        assert_eq!(share(300.0, wanted), [130.0, 100.0, 70.0]);
        // The port stays, also when the name has to give way for it.
        assert_eq!(share(130.0, wanted), [70.0, 0.0, 60.0]);
        assert_eq!(share(100.0, wanted), [50.0, 0.0, 50.0]);
        // A short one never gets more than it needs.
        assert_eq!(share(100.0, [40.0, 30.0, 90.0]), [40.0, 0.0, 60.0]);
        assert_eq!(share(60.0, [40.0, 30.0, 45.0]), [15.0, 0.0, 45.0]);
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
