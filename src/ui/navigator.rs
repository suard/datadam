//! Database Navigator: connections → databases → tables/views.
//! Everything is loaded lazily when you expand a node.

use std::sync::LazyLock;

use iced::mouse::Interaction;
use iced::widget::{
    button, column, container, mouse_area, row, rule, scrollable, space, text, tooltip,
};
use iced::{Alignment, Element, Fill};

use crate::app::{Action, App, ConnState, ConnStatus, Load, Menu, Message, Node};
use crate::config::ConnId;
use crate::db::{TableInfo, TableKind};
use crate::ui::style;

const INDENT: f32 = 16.0;
const ROW_HEIGHT: f32 = 24.0;

/// State shown for connections that were never opened.
static EMPTY: LazyLock<ConnState> = LazyLock::new(ConnState::default);

pub fn view(app: &App) -> Element<'_, Message> {
    let header = row![
        text("Database Navigator").font(style::BOLD),
        space().width(Fill),
        tooltip(
            button(text("+").size(16))
                .style(style::flat)
                .padding([0, 8])
                .on_press(Message::ShowMenu(Menu::NewConnection)),
            tip("New connection"),
            tooltip::Position::Bottom,
        ),
    ]
    .align_y(Alignment::Center);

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
        rule::horizontal(1),
        scrollable(tree.padding(iced::Padding::ZERO.right(10).bottom(10)))
            .height(Fill)
            .width(Fill),
    ]
    .spacing(6)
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
    let (dot, color) = match &state.status {
        ConnStatus::Disconnected => ("○", None),
        ConnStatus::Connecting => ("◌", Some(style::connecting_color())),
        ConnStatus::Connected(_) => ("●", Some(style::connected_color())),
        ConnStatus::Failed(_) => ("●", Some(iced::color!(0xe5484d))),
    };
    let label = row![
        text(dot).color_maybe(color),
        text(name).font(style::BOLD),
        text(driver).size(11).style(style::weak_text),
    ]
    .spacing(6)
    .align_y(Alignment::Center);

    let mut rows = vec![tree_row(
        app,
        node.clone(),
        0,
        Some(open),
        label.into(),
        Message::Toggle(node),
        None,
        Menu::Conn(id),
    )];
    if !open {
        return rows;
    }

    match &state.status {
        ConnStatus::Disconnected => {}
        ConnStatus::Connecting => rows.push(note(1, "Connecting…")),
        ConnStatus::Failed(e) => {
            rows.push(error(1, e));
            rows.push(indent(
                1,
                button(text("Try again").size(12))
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
        Load::Idle | Load::Loading => return vec![note(1, "Loading…")],
        Load::Failed(e) => return vec![error(1, e)],
        Load::Ready(dbs) => dbs,
    };
    let mut rows = Vec::new();
    for db in dbs {
        let node = Node::Db(conn, db.clone());
        let open = app.expanded.contains(&node);
        rows.push(tree_row(
            app,
            node.clone(),
            1,
            Some(open),
            row![text("▣").size(12), text(db)]
                .spacing(6)
                .align_y(Alignment::Center)
                .into(),
            Message::Toggle(node),
            None,
            Menu::Db(conn, db.clone()),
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
    match state.tables.get(db) {
        None | Some(Load::Idle) | Some(Load::Loading) => vec![note(2, "Loading…")],
        Some(Load::Failed(e)) => vec![error(2, e)],
        Some(Load::Ready(list)) if list.is_empty() => vec![note(2, "(no tables)")],
        Some(Load::Ready(list)) => list.iter().map(|t| table_row(app, conn, db, t)).collect(),
    }
}

fn table_row<'a>(app: &'a App, conn: ConnId, db: &str, t: &'a TableInfo) -> Element<'a, Message> {
    let icon = match t.kind {
        TableKind::Table => "▦",
        TableKind::View | TableKind::SystemView => "◫",
    };
    let label: Element<'a, Message> = row![text(icon).size(12), text(&t.name)]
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
    )
}

/// One clickable line in the tree, with an expand arrow if `open` is `Some`.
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
) -> Element<'a, Message> {
    let arrow = match open {
        Some(true) => "▾",
        Some(false) => "▸",
        None => "",
    };
    let content = row![text(arrow).width(12).size(12), label]
        .spacing(4)
        .align_y(Alignment::Center);
    let selected = app.selected.as_ref() == Some(&node);
    let line = container(content)
        .padding([0, 4])
        .height(ROW_HEIGHT)
        .width(Fill)
        .align_y(Alignment::Center)
        .style(move |theme| {
            if selected {
                style::selected_row(theme)
            } else {
                container::Style::default()
            }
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
        container(text(msg.to_string()).size(12).style(style::weak_text))
            .padding([2, 20])
            .into(),
    )
}

fn error<'a>(depth: usize, msg: &str) -> Element<'a, Message> {
    indent(
        depth,
        container(text(msg.to_string()).size(12).style(style::error_text))
            .padding([2, 20])
            .into(),
    )
}

pub fn tip<'a>(content: impl text::IntoFragment<'a>) -> Element<'a, Message> {
    container(text(content).size(13))
        .padding([4, 8])
        .max_width(600)
        .style(style::popup)
        .into()
}
