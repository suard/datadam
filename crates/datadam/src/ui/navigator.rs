//! Database Navigator: connections → databases → tables/views.
//! Everything is loaded lazily when you expand a node.

use std::sync::LazyLock;
use std::time::Instant;

use iced::mouse::Interaction;
use iced::widget::{
    button, column, container, mouse_area, responsive, row, rule, scrollable, space, text, tooltip,
};
use iced::{Alignment, Element, Fill};

use crate::app::{Action, App, ConnState, ConnStatus, Load, Menu, Message, Node};
use crate::ui::anim::{self, Dot};
use crate::ui::driver_icon::driver_icon;
use crate::ui::place::one_line;
use crate::ui::style;
use crate::ui::text_width::shorten_middle;
use datadam_core::domain::{ConnId, ConnectionMode, DriverKind};
use datadam_core::domain::{TableInfo, TableKind};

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

    let mut tree = column![];
    for cfg in &app.config.connections {
        let state = app.conns.get(&cfg.id).unwrap_or(&EMPTY);
        tree = tree.extend(connection_rows(
            app,
            cfg.id,
            cfg.display_name(),
            cfg.driver,
            state,
        ));
    }

    column![
        header,
        progress,
        scrollable(tree.padding(iced::Padding::ZERO.right(10).bottom(10)))
            .id(scroll_id())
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
    driver: DriverKind,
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
    let name = one_line(&name);
    let name = responsive(move |room| {
        let size = style::size::BODY;
        let (name, _) = shorten_middle(&name, 1, room.width, size, style::BOLD);
        let name = text(name).size(size).font(style::BOLD);
        let name = name.wrapping(text::Wrapping::None);
        container(name).center_y(Fill).into()
    });
    label = label.push(name.height(ROW_HEIGHT));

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
                    .style(style::secondary)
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
    let mut line = container(content);
    if selected {
        line = line.id(selected_id());
    }
    let line = line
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

fn scroll_id() -> iced::widget::Id {
    iced::widget::Id::from("navigator-scroll")
}

/// The selected row, so [`reveal_selected`] can find it.
fn selected_id() -> iced::widget::Id {
    iced::widget::Id::from("navigator-selected")
}

/// Where a view (from `view_top`, `view_height` high) must start to show a
/// row from `top` to `bottom`; `None` when it shows the row already.
pub(super) fn scroll_to_show(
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

/// Scrolls the navigator so the selected row is in view.
pub fn reveal_selected<T: Send + 'static>() -> iced::Task<T> {
    use iced::advanced::widget::Operation;
    use iced::advanced::widget::operation::{Outcome, Scrollable, scrollable};
    use iced::widget::operation::AbsoluteOffset;
    use iced::{Rectangle, Vector};

    #[derive(Default)]
    struct Reveal {
        /// The view's height, and the content's top and scroll offset.
        view: Option<(f32, f32, f32)>,
        row: Option<Rectangle>,
    }

    impl<T: 'static> Operation<T> for Reveal {
        fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation<T>)) {
            operate(self);
        }

        fn scrollable(
            &mut self,
            id: Option<&iced::widget::Id>,
            bounds: Rectangle,
            content_bounds: Rectangle,
            translation: Vector,
            _state: &mut dyn Scrollable,
        ) {
            if id == Some(&scroll_id()) {
                self.view = Some((bounds.height, content_bounds.y, translation.y));
            }
        }

        fn container(&mut self, id: Option<&iced::widget::Id>, bounds: Rectangle) {
            if id == Some(&selected_id()) {
                self.row = Some(bounds);
            }
        }

        fn finish(&self) -> Outcome<T> {
            let (Some((height, content_top, offset)), Some(row)) = (self.view, self.row) else {
                return Outcome::None;
            };
            let top = row.y - content_top;
            match scroll_to_show(top, top + row.height, offset, height) {
                Some(y) => Outcome::Chain(Box::new(scrollable::scroll_to(
                    scroll_id(),
                    AbsoluteOffset {
                        x: None,
                        y: Some(y),
                    },
                ))),
                None => Outcome::None,
            }
        }
    }

    iced::advanced::widget::operate(Reveal::default())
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
