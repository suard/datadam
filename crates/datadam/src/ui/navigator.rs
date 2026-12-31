//! Database Navigator: connections → databases → tables/views.
//! Everything is loaded lazily when you expand a node. Only the lines in view
//! are built.

use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::mem::discriminant;
use std::time::Instant;

use iced::mouse::Interaction;
use iced::widget::{
    button, column, container, mouse_area, responsive, row, rule, scrollable, space, text, tooltip,
};
use iced::{Alignment, Element, Fill, Padding, Size};

use crate::app::{Action, App, ConnState, ConnStatus, Menu, Message, Node, Run, Said};
use crate::ui::anim::{self, Dot};
use crate::ui::driver_icon::driver_icon;
use crate::ui::in_view::{self, Item};
use crate::ui::place::one_line;
use crate::ui::style;
use crate::ui::text_width::{measure, shorten_middle};
use datadam_core::domain::{ConnId, ConnectionConfig, ConnectionMode};
use datadam_core::domain::{TableInfo, TableKind};

const INDENT: f32 = 16.0;
pub(crate) const ROW_HEIGHT: f32 = 24.0;
/// Lines built above and below those in view, so fast scrolling looks smooth.
const LINES_AROUND: usize = 10;
/// Around all lines.
const PADDING: Padding = Padding {
    top: 0.0,
    right: 10.0,
    bottom: 10.0,
    left: 0.0,
};
/// Around a note or an error: above and below, and at each side.
const NOTE_PADDING: [f32; 2] = [2.0, 20.0];
const BUSY_PADDING: [f32; 2] = [3.0, 18.0];
const TRY_AGAIN_PADDING: [f32; 2] = [5.0, 10.0];
const SPINNER: f32 = 14.0;
const NO_TABLES: &str = "(no tables)";
/// Texts whose height is remembered. With more it starts again.
const MAX_MEASURED: usize = 20_000;
/// Delay between rows when a freshly loaded list fades in.
const STAGGER_MS: u64 = 18;
/// After this many rows the rest of the list appears at once.
const STAGGER_ROWS: usize = 25;

pub fn view(app: &App) -> Element<'_, Message> {
    let header = row![
        text("Database Navigator")
            .font(style::BOLD)
            .size(style::size::HEADING),
        space().width(Fill),
        explained(
            app,
            button(text("+").size(style::size::HEADING))
                .style(style::flat)
                .padding([0, 8])
                .on_press(Message::ShowMenu(Menu::NewConnection)),
            "New connection",
            tooltip::Position::Bottom,
        ),
    ]
    .align_y(Alignment::Center);

    // A moving line under the header while any connection is busy.
    let busy = app.conns.values().any(ConnState::is_busy);
    let progress = anim::progress_line(busy, app.motion);

    if app.config.connections.is_empty() {
        return column![
            header,
            rule::horizontal(1),
            text("No connections yet.\nClick + to add one.").style(style::weak_text),
        ]
        .spacing(6)
        .into();
    }

    // The lines are made at the layout, when the size is known.
    let lines = responsive(move |size| {
        scrollable(lines_in_view(app, size))
            .id(scroll_id())
            .on_scroll(Message::NavigatorScrolled)
            .height(Fill)
            .width(Fill)
            .into()
    });
    column![header, progress, lines].spacing(4).into()
}

/// The lines in view with some around them, each at its place among all lines.
fn lines_in_view(app: &App, size: Size) -> Element<'_, Message> {
    let runs = app.navigator_runs();
    let heights: Vec<f32> = runs.iter().map(|run| run_height(run, size.width)).collect();
    let all: f32 = heights.iter().sum();
    // The scrollable does not tell a new place when everything fits, so the end
    // is looked at here too.
    let end = (all + PADDING.bottom - size.height).max(0.0);
    let y = app.navigator_scroll.y.min(end);
    let around = LINES_AROUND as f32 * ROW_HEIGHT;
    let (from, to) = (y - around, y + size.height + around);

    let mut items = Vec::new();
    let mut top = 0.0;
    for (run, height) in runs.iter().zip(heights) {
        let (start, end) = (top, top + height);
        top = end;
        if end <= from || start >= to {
            continue;
        }
        let first = ((from - start) / ROW_HEIGHT).max(0.0) as usize;
        let last = ((to - start) / ROW_HEIGHT).ceil() as usize;
        for line in first.min(run.lines() - 1)..last.min(run.lines()) {
            let (key, content) = line_of_run(app, run, line, size.width);
            items.push(Item {
                key,
                at: start + line as f32 * ROW_HEIGHT,
                content,
            });
        }
    }
    let lines = container(in_view::lines(all, items)).width(Fill);
    lines.padding(PADDING).into()
}

/// A line, and what tells it from the others.
fn line_of_run<'a>(
    app: &'a App,
    run: &Run<'a>,
    line: usize,
    width: f32,
) -> (u64, Element<'a, Message>) {
    match *run {
        Run::Connection(cfg) => (key_of(&cfg.id), connection_row(app, cfg)),
        Run::Status {
            conn,
            database,
            status,
        } => {
            let key = key_of(&(conn, database, discriminant(&status)));
            (
                key,
                status_line(app, conn, run_depth(database), status, width),
            )
        }
        Run::Databases {
            conn,
            first,
            names,
            open,
            loaded,
        } => {
            let name = &names[line];
            let open = open && line + 1 == names.len();
            let row = database_row(app, conn, name, open, (loaded, first + line));
            (key_of(&(conn, name)), row)
        }
        Run::Tables {
            conn,
            database,
            tables,
            loaded,
        } => {
            let table = &tables[line];
            let row = table_row(app, conn, database, table, loaded, line);
            (key_of(&(conn, database, &table.name)), row)
        }
    }
}

fn key_of(line: &impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    line.hash(&mut hasher);
    hasher.finish()
}

/// How high the lines of a run are together, in a view of this width.
pub(crate) fn run_height(run: &Run<'_>, width: f32) -> f32 {
    match run {
        Run::Status {
            database, status, ..
        } => status_height(*status, run_depth(*database), width),
        run => run.lines() as f32 * ROW_HEIGHT,
    }
}

/// How far a line that only says something is indented.
fn run_depth(database: Option<&str>) -> usize {
    1 + usize::from(database.is_some())
}

/// A status line is as high as its text needs.
fn status_height(status: Said<'_>, depth: usize, width: f32) -> f32 {
    let one_line = style::size::SMALL * 1.3;
    match status {
        Said::Connecting | Said::LoadingDatabases | Said::LoadingTables => {
            SPINNER.max(one_line) + 2.0 * BUSY_PADDING[0]
        }
        Said::TryAgain => one_line + 2.0 * TRY_AGAIN_PADDING[0],
        Said::ConnectFailed(text, _)
        | Said::DatabasesFailed(text, _)
        | Said::TablesFailed(text, _) => text_height(text, depth, width),
        Said::Server(info) => text_height(&info.label(), depth, width),
        Said::NoTables => text_height(NO_TABLES, depth, width),
    }
}

/// The height of a note or an error, which can take more than one line.
fn text_height(text: &str, depth: usize, width: f32) -> f32 {
    thread_local! {
        /// Of the texts measured for one width: each frame asks for all of them.
        static MEASURED: RefCell<(f32, HashMap<u64, f32>)> = RefCell::default();
    }
    let beside = PADDING.right + depth as f32 * INDENT + 2.0 * NOTE_PADDING[1];
    let room = (width - beside).max(0.0);
    MEASURED.with_borrow_mut(|(of, heights)| {
        if *of != width || heights.len() > MAX_MEASURED {
            *of = width;
            heights.clear();
        }
        *heights.entry(key_of(&(depth, text))).or_insert_with(|| {
            let size = measure(text, style::size::SMALL, style::SANS, room);
            size.height + 2.0 * NOTE_PADDING[0]
        })
    })
}

fn connection_row<'a>(app: &'a App, cfg: &ConnectionConfig) -> Element<'a, Message> {
    let (id, driver) = (cfg.id, cfg.driver);
    let node = Node::Conn(id);
    let open = app.expanded.contains(&node);
    let state = app.conns.get(&id);
    let dot = match state.map(|s| &s.status) {
        None | Some(ConnStatus::Disconnected) => Dot::Disconnected,
        Some(ConnStatus::Connecting) => Dot::Connecting,
        Some(ConnStatus::Connected(_)) => Dot::Connected,
        Some(ConnStatus::Failed(_)) => Dot::Failed,
    };
    let mut label = row![
        anim::status_dot(dot, state.and_then(|s| s.since), app.motion),
        explained(
            app,
            driver_icon(driver),
            driver.label(),
            tooltip::Position::Bottom,
        ),
    ]
    .spacing(6)
    .align_y(Alignment::Center);
    // Only the icon here, where room is short; the tooltip says what it means.
    let mode_tip = match app.mode(id) {
        ConnectionMode::ReadOnly => {
            Some(("🔒", "Read only: writing SQL and row edits are refused"))
        }
        ConnectionMode::Cautious => Some(("⚠", "Cautious: asks before changing data")),
        ConnectionMode::Normal => None,
    };
    if let Some((icon, explanation)) = mode_tip {
        let cautious = app.mode(id) == ConnectionMode::Cautious;
        label = label.push(explained(
            app,
            text(icon).size(style::size::SMALL).style(move |t| {
                if cautious {
                    style::caution_text(t)
                } else {
                    style::weak_text(t)
                }
            }),
            explanation,
            tooltip::Position::Bottom,
        ));
    }
    // Last, and shortened when it is too long: a second line would run into
    // the next row, and the mark has to stay visible.
    let name = one_line(&cfg.display_name());
    let name = responsive(move |room| {
        let size = style::size::BODY;
        let (name, _) = shorten_middle(&name, 1, room.width, size, style::BOLD);
        let name = text(name).size(size).font(style::BOLD);
        let name = name.wrapping(text::Wrapping::None);
        container(name).center_y(Fill).into()
    });
    label = label.push(name.height(ROW_HEIGHT));

    tree_row(
        app,
        node.clone(),
        0,
        Some(open),
        label.into(),
        Message::Toggle(node),
        None,
        Menu::Conn(id),
        None,
    )
}

/// `appear` is as in [`tree_row`].
fn database_row<'a>(
    app: &'a App,
    conn: ConnId,
    name: &'a str,
    open: bool,
    appear: (Option<Instant>, usize),
) -> Element<'a, Message> {
    let node = Node::Db(conn, name.into());
    tree_row(
        app,
        node.clone(),
        1,
        Some(open),
        row![text("▣").size(style::size::SMALL), text(name)]
            .spacing(6)
            .align_y(Alignment::Center)
            .into(),
        Message::Toggle(node),
        None,
        Menu::Db(conn, name.into()),
        Some(appear),
    )
}

/// As high as [`status_height`] says.
fn status_line<'a>(
    app: &App,
    conn: ConnId,
    depth: usize,
    status: Said<'a>,
    width: f32,
) -> Element<'a, Message> {
    let line = match status {
        Said::Connecting => busy(app, "Connecting…"),
        Said::LoadingDatabases => busy(app, "Loading databases…"),
        Said::LoadingTables => busy(app, "Loading tables…"),
        Said::ConnectFailed(e, since)
        | Said::DatabasesFailed(e, since)
        | Said::TablesFailed(e, since) => error(app, e, since),
        Said::TryAgain => button(text("Try again").size(style::size::SMALL))
            .style(style::secondary)
            .padding(TRY_AGAIN_PADDING)
            .on_press(Message::Do(Action::Connect(conn)))
            .into(),
        Said::Server(info) => note(info.label()),
        Said::NoTables => note(NO_TABLES),
    };
    let line = container(indent(depth, line));
    line.height(status_height(status, depth, width)).into()
}

fn table_row<'a>(
    app: &'a App,
    conn: ConnId,
    db: &str,
    t: &'a TableInfo,
    loaded: Option<Instant>,
    index: usize,
) -> Element<'a, Message> {
    let icon = match t.kind {
        TableKind::Table => "▦",
        TableKind::View | TableKind::SystemView => "◫",
    };
    let label: Element<'a, Message> = row![text(icon).size(style::size::SMALL), text(&t.name)]
        .spacing(6)
        .align_y(Alignment::Center)
        .into();

    let mut tip_text = String::new();
    if let Some(engine) = &t.engine {
        tip_text.push_str(&format!("Engine: {engine}\n"));
    }
    if let Some(rows) = t.rows_estimate {
        tip_text.push_str(&format!("± {rows} rows\n"));
    }
    if !t.comment.is_empty() {
        tip_text.push_str(&t.comment);
    }
    let label = if tip_text.trim().is_empty() {
        label
    } else {
        explained(
            app,
            label,
            tip_text.trim_end().to_string(),
            tooltip::Position::Right,
        )
    };

    let node = Node::Table(conn, db.to_string(), t.name.clone());
    tree_row(
        app,
        node.clone(),
        2,
        None,
        label,
        Message::Select(node),
        Some(Message::Do(Action::OpenData {
            conn,
            database: db.to_string(),
            table: t.name.clone(),
        })),
        Menu::Table(conn, db.to_string(), t.name.clone()),
        Some((loaded, index)),
    )
}

/// One clickable line in the tree, with an expand arrow if `open` is `Some`.
/// `appear` is (when the list was loaded, position in it): new rows fade in
/// and slide from the left one after another.
#[allow(clippy::too_many_arguments)]
fn tree_row<'a>(
    app: &App,
    node: Node,
    depth: usize,
    open: Option<bool>,
    label: Element<'a, Message>,
    on_press: Message,
    on_double_click: Option<Message>,
    menu: Menu,
    appear: Option<(Option<Instant>, usize)>,
) -> Element<'a, Message> {
    let arrow: Element<'a, Message> = match open {
        Some(open) => anim::arrow(open, app.toggled.get(&node).copied(), app.motion),
        None => space().width(12).into(),
    };
    let shown = match appear {
        Some((loaded, i)) => {
            app.motion
                .staggered(loaded, i.min(STAGGER_ROWS) as u64 * STAGGER_MS, 280)
        }
        None => 1.0,
    };
    let slide = anim::lerp(14.0, 0.0, shown);
    let content = row![space().width(slide), arrow, label]
        .spacing(4)
        .align_y(Alignment::Center);

    let selected = app.selected.as_ref() == Some(&node);
    let highlight = app.motion.progress(app.selected_at, 180);
    let line = container(content)
        .padding([0, 4])
        .height(ROW_HEIGHT)
        .width(Fill)
        .align_y(Alignment::Center)
        .style(move |theme| {
            let mut style = if selected {
                style::selected_row(highlight)(theme)
            } else {
                container::Style::default()
            };
            if shown < 1.0 {
                style.text_color = Some(theme.palette().text.scale_alpha(shown));
            }
            style
        });
    let mut area = mouse_area(line)
        .on_press(on_press)
        .on_right_press(Message::ShowMenu(menu))
        .interaction(Interaction::Pointer);
    if let Some(msg) = on_double_click {
        area = area.on_double_click(msg);
    }
    indent(depth, area.into())
}

fn indent(depth: usize, content: Element<'_, Message>) -> Element<'_, Message> {
    row![space().width(depth as f32 * INDENT), content].into()
}

fn note<'a>(msg: impl text::IntoFragment<'a>) -> Element<'a, Message> {
    let msg = text(msg).size(style::size::SMALL).style(style::weak_text);
    let msg = msg.wrapping(text::Wrapping::WordOrGlyph);
    container(msg).padding(NOTE_PADDING).into()
}

/// "Working on it" line: a spinner with a gently pulsing label.
fn busy<'a>(app: &App, msg: &'a str) -> Element<'a, Message> {
    let pulse = app.motion.pulse(1200);
    container(
        row![
            anim::spinner(SPINNER, app.motion),
            text(msg)
                .size(style::size::SMALL)
                .wrapping(text::Wrapping::None)
                .style(move |t| style::faded(style::weak_text(t), 0.6 + 0.4 * pulse)),
        ]
        .spacing(8)
        .align_y(Alignment::Center),
    )
    .padding(BUSY_PADDING)
    .into()
}

/// An error line that shakes when it appears.
fn error<'a>(app: &App, msg: &'a str, since: Option<Instant>) -> Element<'a, Message> {
    let shake = app.motion.shake(since, 500);
    let msg = text(msg).size(style::size::SMALL).style(style::error_text);
    // A name in it can be one very long word.
    let msg = msg.wrapping(text::Wrapping::WordOrGlyph);
    let [above, beside] = NOTE_PADDING;
    container(msg)
        .padding(Padding {
            top: above,
            bottom: above,
            left: beside + shake,
            right: beside - shake,
        })
        .into()
}

/// Content with a tooltip, but not while a menu or a dialog is open: a tooltip
/// is on top of everything, and it stays until the mouse moves.
pub(super) fn explained<'a>(
    app: &App,
    content: impl Into<Element<'a, Message>>,
    explanation: impl text::IntoFragment<'a>,
    position: tooltip::Position,
) -> Element<'a, Message> {
    if app.menu.is_some() || app.modal_open() {
        return content.into();
    }
    tooltip(content, tip(explanation), position).into()
}

pub fn tip<'a, M: 'a>(content: impl text::IntoFragment<'a>) -> Element<'a, M> {
    // A name can be one very long word.
    let content = text(content).wrapping(text::Wrapping::WordOrGlyph);
    container(content.size(style::size::SMALL))
        .padding([4, 8])
        .max_width(600)
        .style(style::popup)
        .into()
}

pub(crate) fn scroll_id() -> iced::widget::Id {
    iced::widget::Id::from("navigator-scroll")
}

/// Where a view (from `view_top`, `view_height` high) must start to show a
/// row from `top` to `bottom`; `None` when it shows the row already.
pub(crate) fn scroll_to_show(
    top: f32,
    bottom: f32,
    view_top: f32,
    view_height: f32,
) -> Option<f32> {
    if top < view_top {
        Some(top)
    } else if bottom > view_top + view_height {
        Some(bottom - view_height)
    } else {
        None
    }
}

#[cfg(test)]
mod reveal_tests {
    use super::scroll_to_show;

    // A 100 px high view of the content from y = 50.
    #[test]
    fn a_row_in_view_needs_no_scroll() {
        assert_eq!(scroll_to_show(60.0, 84.0, 50.0, 100.0), None);
    }

    #[test]
    fn a_row_above_scrolls_up_to_it() {
        assert_eq!(scroll_to_show(20.0, 44.0, 50.0, 100.0), Some(20.0));
    }

    #[test]
    fn a_row_below_scrolls_down_until_it_fits() {
        assert_eq!(scroll_to_show(160.0, 184.0, 50.0, 100.0), Some(84.0));
    }
}
