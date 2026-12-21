//! The view: layout, menu bar, popup menus and the connection dialog.

pub mod connection_dialog;
pub mod highlight;
pub mod navigator;
pub mod results;
pub mod style;
pub mod tabs;
pub mod widgets;

use iced::widget::{
    button, center, column, container, mouse_area, opaque, pane_grid, pin, row, rule, scrollable,
    space, stack, text,
};
use iced::{Alignment, Element, Fill, Point};

use crate::app::{Action, App, MainPane, Menu, Message, OpenMenu, ThemeChoice};
use crate::config::DriverKind;
use crate::db::mysql::quote_ident;

const MENU_BAR_HEIGHT: f32 = 32.0;
const MENU_WIDTH: f32 = 240.0;
const MENU_ITEM_HEIGHT: f32 = 30.0;

pub fn view(app: &App) -> Element<'_, Message> {
    let panes = pane_grid(&app.panes, |_pane, kind, _maximized| {
        let body: Element<'_, Message> = match kind {
            MainPane::Navigator => navigator::view(app),
            MainPane::Center => center_pane(app),
            MainPane::Log => log_pane(app),
        };
        pane_grid::Content::new(container(body).padding(6).width(Fill).height(Fill))
            .style(style::pane)
    })
    .on_resize(8, Message::PaneResized)
    .spacing(3);

    let mut layers = stack![column![menu_bar(), panes]];
    if let Some(dialog) = &app.dialog {
        layers = layers.push(modal(dialog.view().map(Message::Dialog)));
    }
    if let Some(open) = &app.menu {
        layers = layers.push(popup_menu(app, open));
    }
    widgets::track_pointer(&app.pointer, layers)
}

fn menu_bar<'a>() -> Element<'a, Message> {
    let entries = [
        ("File", Menu::File),
        ("SQL", Menu::Sql),
        ("View", Menu::View),
    ];
    let width = 64.0;
    let buttons = row(entries.into_iter().enumerate().map(|(i, (label, menu))| {
        let at = Point::new(4.0 + i as f32 * (width + 2.0), MENU_BAR_HEIGHT);
        button(text(label).align_x(Alignment::Center).width(Fill))
            .width(width)
            .style(style::flat)
            .on_press(Message::ShowMenuAt(menu, at))
            .into()
    }))
    .spacing(2);
    container(buttons)
        .padding([2, 4])
        .height(MENU_BAR_HEIGHT)
        .width(Fill)
        .align_y(Alignment::Center)
        .style(style::bar)
        .into()
}

fn center_pane(app: &App) -> Element<'_, Message> {
    if app.tabs.is_empty() {
        return tabs::welcome(app.config.connections.is_empty());
    }
    let tab_bar = scrollable(
        row(app.tabs.iter().map(|tab| {
            let active = app.active_tab == Some(tab.id);
            let label = button(text(&tab.title).size(13))
                .style(style::toggle(active))
                .on_press(Message::Do(Action::ActivateTab(tab.id)));
            let close = button(text("✖").size(11))
                .style(style::flat)
                .padding([4, 6])
                .on_press(Message::Do(Action::CloseTab(tab.id)));
            mouse_area(row![label, close].spacing(1).align_y(Alignment::Center))
                .on_middle_press(Message::Do(Action::CloseTab(tab.id)))
                .into()
        }))
        .spacing(8)
        .padding(iced::Padding::ZERO.bottom(8)),
    )
    .horizontal();

    let content = app
        .active_tab
        .and_then(|id| app.tab(id))
        .map(|tab| tabs::view(tab, app.conns.get(&tab.conn)))
        .unwrap_or_else(|| space().into());

    column![tab_bar, rule::horizontal(1), content]
        .spacing(6)
        .into()
}

fn log_pane(app: &App) -> Element<'_, Message> {
    let header = row![
        text("Log").font(style::BOLD),
        text(format!("{} tab(s)", app.tabs.len()))
            .size(12)
            .style(style::weak_text),
    ]
    .spacing(10)
    .align_y(Alignment::Center);
    let lines = column(
        app.log
            .iter()
            .map(|line| text(line).size(12).font(style::MONO).into()),
    );
    column![
        header,
        scrollable(lines).anchor_bottom().width(Fill).height(Fill)
    ]
    .spacing(4)
    .into()
}

fn modal<'a>(content: Element<'a, Message>) -> Element<'a, Message> {
    // `opaque` keeps clicks and hovers from reaching the UI behind the dialog.
    opaque(center(content).style(style::backdrop))
}

// ---------------------------------------------------------------------------
// Popup menus
// ---------------------------------------------------------------------------

enum Item {
    Entry(String, Option<Message>),
    Separator,
}

fn entry(label: impl Into<String>, message: Message) -> Item {
    Item::Entry(label.into(), Some(message))
}

fn menu_items(app: &App, menu: &Menu) -> Vec<Item> {
    match menu {
        Menu::File => {
            let mut items: Vec<Item> = DriverKind::ALL
                .into_iter()
                .map(|kind| {
                    entry(
                        format!("New {} connection…", kind.label()),
                        Message::Do(Action::NewConnection(kind)),
                    )
                })
                .collect();
            items.push(Item::Separator);
            items.push(entry("Quit", Message::CloseRequested));
            items
        }
        Menu::Sql => vec![Item::Entry(
            "New SQL editor".into(),
            app.default_conn().map(|conn| {
                Message::Do(Action::OpenSql {
                    conn,
                    database: None,
                    sql: String::new(),
                })
            }),
        )],
        Menu::View => [
            ("System theme", ThemeChoice::System),
            ("Light theme", ThemeChoice::Light),
            ("Dark theme", ThemeChoice::Dark),
        ]
        .into_iter()
        .map(|(label, choice)| {
            let mark = if app.theme == choice { "✔ " } else { "    " };
            entry(format!("{mark}{label}"), Message::SetTheme(choice))
        })
        .collect(),
        Menu::NewConnection => DriverKind::ALL
            .into_iter()
            .map(|kind| entry(kind.label(), Message::Do(Action::NewConnection(kind))))
            .collect(),
        Menu::Conn(id) => {
            let id = *id;
            let connected = app.conns.get(&id).is_some_and(|s| s.is_connected());
            let mut items = vec![
                entry(
                    "New SQL editor",
                    Message::Do(Action::OpenSql {
                        conn: id,
                        database: None,
                        sql: String::new(),
                    }),
                ),
                Item::Separator,
            ];
            if connected {
                items.push(entry("Refresh", Message::Do(Action::RefreshDatabases(id))));
                items.push(entry("Disconnect", Message::Do(Action::Disconnect(id))));
            } else {
                items.push(entry("Connect", Message::Do(Action::Connect(id))));
            }
            items.push(Item::Separator);
            items.push(entry("Edit…", Message::Do(Action::EditConnection(id))));
            items.push(entry("Delete", Message::Do(Action::DeleteConnection(id))));
            items
        }
        Menu::Db(conn, db) => vec![
            entry(
                "New SQL editor",
                Message::Do(Action::OpenSql {
                    conn: *conn,
                    database: Some(db.clone()),
                    sql: String::new(),
                }),
            ),
            entry(
                "Refresh tables",
                Message::Do(Action::LoadTables(*conn, db.clone())),
            ),
            entry("Copy name", Message::Copy(db.clone())),
        ],
        Menu::Table(conn, db, table) => vec![
            entry(
                "View data",
                Message::Do(Action::OpenData {
                    conn: *conn,
                    database: db.clone(),
                    table: table.clone(),
                }),
            ),
            entry(
                "Structure",
                Message::Do(Action::OpenStructure {
                    conn: *conn,
                    database: db.clone(),
                    table: table.clone(),
                }),
            ),
            entry(
                "SELECT in SQL editor",
                Message::Do(Action::OpenSql {
                    conn: *conn,
                    database: Some(db.clone()),
                    sql: format!("SELECT *\nFROM {}\nLIMIT 100;", quote_ident(table)),
                }),
            ),
            entry("Copy name", Message::Copy(table.clone())),
        ],
        Menu::Cell { tab, row, col } => {
            let Some((value, row_tsv)) = app.cell_texts(*tab, *row, *col) else {
                return Vec::new();
            };
            vec![
                entry("Copy value", Message::Copy(value)),
                entry("Copy row (TSV)", Message::Copy(row_tsv)),
                entry("Copy all (TSV with header)", Message::CopyResult(*tab)),
            ]
        }
    }
}

fn popup_menu<'a>(app: &'a App, open: &'a OpenMenu) -> Element<'a, Message> {
    let items = menu_items(app, &open.menu);
    if items.is_empty() {
        return space().into();
    }
    let height: f32 = items
        .iter()
        .map(|i| match i {
            Item::Entry(..) => MENU_ITEM_HEIGHT,
            Item::Separator => 9.0,
        })
        .sum::<f32>()
        + 10.0;

    let list = column(items.into_iter().map(|item| {
        match item {
            Item::Entry(label, message) => button(text(label).size(14))
                .width(Fill)
                .height(MENU_ITEM_HEIGHT)
                .padding([5, 10])
                .style(style::flat)
                .on_press_maybe(message)
                .into(),
            Item::Separator => container(rule::horizontal(1)).padding([4, 4]).into(),
        }
    }));
    let menu = container(list)
        .padding(4)
        .width(MENU_WIDTH)
        .style(style::popup);

    // Keep the menu inside the window.
    let bounds = app.pointer.bounds();
    let x = open.at.x.min(bounds.width - MENU_WIDTH - 4.0).max(0.0);
    let y = open.at.y.min(bounds.height - height - 4.0).max(0.0);

    stack![
        mouse_area(space().width(Fill).height(Fill))
            .on_press(Message::CloseMenu)
            .on_right_press(Message::CloseMenu),
        pin(menu).x(x).y(y),
    ]
    .into()
}
