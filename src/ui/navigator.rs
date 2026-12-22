//! Database Navigator: connections → databases → tables/views.
//! Everything is loaded lazily when you expand a node.

use std::sync::LazyLock;
use std::time::Instant;

use iced::mouse::Interaction;
use iced::widget::{
    button, column, container, mouse_area, row, rule, scrollable, space, text, tooltip,
};
use iced::{Alignment, Element, Fill};

use crate::app::{Action, App, ConnState, ConnStatus, Load, Menu, Message, Node};
use crate::config::{ConnId, ConnectionMode};
use crate::db::{TableInfo, TableKind};
use crate::ui::anim::{self, Dot};
use crate::ui::style;

const INDENT: f32 = 16.0;
const ROW_HEIGHT: f32 = 24.0;
/// Delay between rows when a freshly loaded list fades in.
const STAGGER_MS: u64 = 18;
/// After this many rows the rest of the list appears at once.
const STAGGER_ROWS: usize = 25;

/// State shown for connections that were never opened.
static EMPTY: LazyLock<ConnState> = LazyLock::new(ConnState::default);

pub fn view(app: &App) -> Element<'_, Message> {
    let header = row![
        text("Database Navigator")
            .font(style::BOLD)
            .size(style::size::HEADING),
        space().width(Fill),
        tooltip(
            button(text("+").size(style::size::HEADING))
                .style(style::flat)
                .padding([0, 8])
                .on_press(Message::ShowMenu(Menu::NewConnection)),
            tip("New connection"),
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

    let mut tree = column![];
    for cfg in &app.config.connections {
        let state = app.conns.get(&cfg.id).unwrap_or(&EMPTY);
        tree = tree.extend(connection_rows(
            app,
            cfg.id,
            cfg.display_name(),
            cfg.driver.label(),
            state,
        ));
    }

    column![
        header,
        progress,
        scrollable(tree.padding(iced::Padding::ZERO.right(10).bottom(10)))
            .height(Fill)
            .width(Fill),
    ]
    .spacing(4)
    .into()
}

fn connection_rows<'a>(
    app: &'a App,
    id: ConnId,
    name: String,
    driver: &'static str,
    state: &'a ConnState,
) -> Vec<Element<'a, Message>> {
    let node = Node::Conn(id);
    let open = app.expanded.contains(&node);
    let dot = match &state.status {
        ConnStatus::Disconnected => Dot::Disconnected,
        ConnStatus::Connecting => Dot::Connecting,
        ConnStatus::Connected(_) => Dot::Connected,
        ConnStatus::Failed(_) => Dot::Failed,
    };
    let mut label = row![
        anim::status_dot(dot, state.since, app.motion),
        text(name).font(style::BOLD),
        text(driver)
            .size(style::size::SMALL)
            .style(style::weak_text),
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
        label = label.push(tooltip(
            text(icon).size(style::size::SMALL).style(move |t| {
                if cautious {
                    style::caution_text(t)
                } else {
                    style::weak_text(t)
                }
            }),
            tip(explanation),
            tooltip::Position::Bottom,
        ));
    }

    let mut rows = vec![tree_row(
        app,
        node.clone(),
        0,
        Some(open),
        label.into(),
        Message::Toggle(node),
        None,
        Menu::Conn(id),
        None,
    )];
    if !open {
        return rows;
    }

    match &state.status {
        ConnStatus::Disconnected => {}
        ConnStatus::Connecting => rows.push(busy(app, 1, "Connecting…")),
        ConnStatus::Failed(e) => {
            rows.push(error(app, 1, e, state.since));
            rows.push(indent(
                1,
                button(text("Try again").size(style::size::SMALL))
                    .style(button::secondary)
                    .on_press(Message::Do(Action::Connect(id)))
                    .into(),
            ));
        }
        ConnStatus::Connected(info) => {
            rows.push(note(1, &info.label()));
            rows.extend(database_rows(app, id, state));
        }
    }
    rows
}

fn database_rows<'a>(
    app: &'a App,
    conn: ConnId,
    state: &'a ConnState,
) -> Vec<Element<'a, Message>> {
    let dbs = match &state.databases {
        Load::Idle | Load::Loading => return vec![busy(app, 1, "Loading databases…")],
        Load::Failed(e) => return vec![error(app, 1, e, state.databases_loaded)],
        Load::Ready(dbs) => dbs,
    };
    let mut rows = Vec::new();
    for (i, db) in dbs.iter().enumerate() {
        let node = Node::Db(conn, db.clone());
        let open = app.expanded.contains(&node);
        rows.push(tree_row(
            app,
            node.clone(),
            1,
            Some(open),
            row![text("▣").size(style::size::SMALL), text(db)]
                .spacing(6)
                .align_y(Alignment::Center)
                .into(),
            Message::Toggle(node),
            None,
            Menu::Db(conn, db.clone()),
            Some((state.databases_loaded, i)),
        ));
        if open {
            rows.extend(table_rows(app, conn, db, state));
        }
    }
    rows
}

fn table_rows<'a>(
    app: &'a App,
    conn: ConnId,
    db: &'a str,
    state: &'a ConnState,
) -> Vec<Element<'a, Message>> {
    let loaded = state.tables_loaded.get(db).copied();
    match state.tables.get(db) {
        None | Some(Load::Idle) | Some(Load::Loading) => vec![busy(app, 2, "Loading tables…")],
        Some(Load::Failed(e)) => vec![error(app, 2, e, loaded)],
        Some(Load::Ready(list)) if list.is_empty() => vec![note(2, "(no tables)")],
        Some(Load::Ready(list)) => list
            .iter()
            .enumerate()
            .map(|(i, t)| table_row(app, conn, db, t, loaded, i))
            .collect(),
    }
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
        tooltip(
            label,
            tip(tip_text.trim_end().to_string()),
            tooltip::Position::Right,
        )
        .into()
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

fn note<'a>(depth: usize, msg: &str) -> Element<'a, Message> {
    indent(
        depth,
        container(
            text(msg.to_string())
                .size(style::size::SMALL)
                .style(style::weak_text),
        )
        .padding([2, 20])
        .into(),
    )
}

/// "Working on it" line: a spinner with a gently pulsing label.
fn busy<'a>(app: &App, depth: usize, msg: &str) -> Element<'a, Message> {
    let pulse = app.motion.pulse(1200);
    indent(
        depth,
        container(
            row![
                anim::spinner(14.0, app.motion),
                text(msg.to_string())
                    .size(style::size::SMALL)
                    .style(move |t| style::faded(style::weak_text(t), 0.6 + 0.4 * pulse)),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        )
        .padding([3, 18])
        .into(),
    )
}

/// An error line that shakes when it appears.
fn error<'a>(app: &App, depth: usize, msg: &str, since: Option<Instant>) -> Element<'a, Message> {
    let shake = app.motion.shake(since, 500);
    indent(
        depth,
        container(
            text(msg.to_string())
                .size(style::size::SMALL)
                .style(style::error_text),
        )
        .padding(iced::Padding {
            top: 2.0,
            bottom: 2.0,
            left: 20.0 + shake,
            right: 20.0 - shake,
        })
        .into(),
    )
}

pub fn tip<'a, M: 'a>(content: impl text::IntoFragment<'a>) -> Element<'a, M> {
    container(text(content).size(style::size::SMALL))
        .padding([4, 8])
        .max_width(600)
        .style(style::popup)
        .into()
}
