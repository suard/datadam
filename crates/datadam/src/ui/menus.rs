//! The menu bar, and the menus that open from it, from a button or with the right
//! mouse button.

use std::time::Instant;

use iced::widget::{
    button, column, container, float, hover, mouse_area, opaque, pin, row, rule, space, stack, text,
};
use iced::{Alignment, Element, Fill, Point, Vector};

use super::driver_icon::driver_icon;
use super::{anim, focus, style, updates};
use crate::app::{Action, App, Menu, Message, OpenMenu, SavedQueryMessage, TabKind, ThemeChoice};
use datadam_core::domain::DriverKind;

const MENU_BAR_HEIGHT: f32 = 32.0;
const MENU_WIDTH: f32 = 260.0;
const MENU_ITEM_HEIGHT: f32 = 30.0;

const MENU_BAR: [(&str, Menu); 4] = [
    ("File", Menu::File),
    ("SQL", Menu::Sql),
    ("View", Menu::View),
    ("Help", Menu::Help),
];
const MENU_TITLE_WIDTH: f32 = 64.0;

/// Where the menu of the title at `i` in the menu bar opens.
fn below_title(i: usize) -> Point {
    Point::new(4.0 + i as f32 * (MENU_TITLE_WIDTH + 2.0), MENU_BAR_HEIGHT)
}

/// The place in the menu bar of the menu that is open.
fn open_title(app: &App) -> Option<usize> {
    let open = app.menu.as_ref()?;
    MENU_BAR.iter().position(|(_, menu)| *menu == open.menu)
}

/// A press opens a menu, not a click, so that it can also be dragged to an
/// entry. While one is open the mouse only has to come over another title.
pub(super) fn menu_bar(app: &App) -> Element<'_, Message> {
    let open = open_title(app);
    let titles = row(MENU_BAR.into_iter().enumerate().map(|(i, (label, menu))| {
        let title = |lit| {
            container(text(label))
                .center_x(MENU_TITLE_WIDTH)
                .padding([5, 0])
                .style(style::menu_title(lit))
        };
        let at = below_title(i);
        // While a menu is open only its own title is lit: a key can open
        // another one than that under the mouse.
        let is_open = open == Some(i);
        let title = mouse_area(hover(title(is_open), title(is_open || open.is_none())))
            .on_press(Message::ShowMenuAt(menu.clone(), at));
        match open {
            Some(open) if open != i => {
                let go = Message::MoveToMenu {
                    menu,
                    at,
                    focus: false,
                };
                title.on_enter(go.clone()).on_move(move |_| go.clone())
            }
            _ => title,
        }
        .into()
    }))
    .spacing(2);
    let bar = container(titles)
        .padding([2, 4])
        .height(MENU_BAR_HEIGHT)
        .width(Fill)
        .align_y(Alignment::Center)
        .style(style::bar);
    // An open menu leaves the bar free, so this closes it there.
    let close = open.map(|_| Message::CloseMenu);
    let bar = mouse_area(bar);
    match close {
        Some(close) => bar.on_press(close.clone()).on_right_press(close),
        None => bar,
    }
    .into()
}

pub(super) enum Item {
    Entry(String, Option<Message>),
    /// An entry that is on or off.
    Check(String, bool, Option<Message>),
    /// A new connection of this type.
    Connection(DriverKind),
    /// Opens another menu next to this one.
    Submenu(String, Menu),
    Separator,
}

impl Item {
    fn height(&self) -> f32 {
        match self {
            Item::Separator => 9.0,
            _ => MENU_ITEM_HEIGHT,
        }
    }
}

fn entry(label: impl Into<String>, message: Message) -> Item {
    Item::Entry(label.into(), Some(message))
}

fn menu_items(app: &App, menu: &Menu) -> Vec<Item> {
    match menu {
        Menu::File => vec![
            Item::Submenu("New connection".into(), Menu::NewConnection),
            Item::Separator,
            entry("Quit", Message::CloseRequested),
        ],
        Menu::Sql => {
            let new = app.default_conn().map(|conn| {
                Message::Do(Action::OpenSql {
                    conn,
                    database: None,
                    sql: String::new(),
                })
            });
            let in_view = app.active_tab.and_then(|id| app.tab(id));
            let has_sql = in_view.is_some_and(|tab| matches!(tab.kind, TabKind::Sql(_)));
            let save = |message| has_sql.then_some(Message::SavedQueries(message));
            vec![
                Item::Entry("New SQL editor".into(), new),
                Item::Separator,
                entry(
                    "Saved queries…",
                    Message::SavedQueries(SavedQueryMessage::Find),
                ),
                Item::Entry("Save query".into(), save(SavedQueryMessage::Save)),
                Item::Entry("Save query as…".into(), save(SavedQueryMessage::SaveAs)),
            ]
        }
        Menu::View => {
            let mut items: Vec<Item> = [
                ("System theme", ThemeChoice::System),
                ("Light theme", ThemeChoice::Light),
                ("Dark theme", ThemeChoice::Dark),
            ]
            .into_iter()
            .map(|(label, choice)| {
                let set = Message::SetTheme(choice);
                Item::Check(label.into(), app.theme == choice, Some(set))
            })
            .collect();
            items.push(Item::Separator);
            items.push(Item::Check(
                "Animations".into(),
                app.motion.enabled,
                Some(Message::ToggleAnimations),
            ));
            items.push(Item::Check(
                "Monospaced table font".into(),
                app.mono_grid,
                Some(Message::ToggleMonoGrid),
            ));
            items
        }
        Menu::Help => updates::help_menu(app),
        Menu::NewConnection => DriverKind::ALL.into_iter().map(Item::Connection).collect(),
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
            entry(
                "Copy name",
                Message::Copy(db.clone(), format!("Database name {db}")),
            ),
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
                    sql: format!(
                        "SELECT *\nFROM {}\nLIMIT 100;",
                        app.dialect(*conn).quote_ident(table)
                    ),
                }),
            ),
            entry(
                "Copy name",
                Message::Copy(table.clone(), format!("Table name {table}")),
            ),
        ],
        Menu::Value(value) => vec![entry(
            "Copy value",
            Message::Copy(value.clone(), "Cell value".into()),
        )],
        Menu::Cell { tab, row, col } => {
            let rows = app.shown_rows(*tab);
            if rows.is_none_or(|rows| rows.cell(*row, *col).is_none()) {
                return Vec::new();
            }
            let mut items = vec![
                entry(
                    "Copy value",
                    Message::CopyCell {
                        tab: *tab,
                        row: *row,
                        col: *col,
                    },
                ),
                entry(
                    "Copy row (TSV)",
                    Message::CopyRow {
                        tab: *tab,
                        row: *row,
                    },
                ),
                entry("Copy all (TSV with header)", Message::CopyResult(*tab)),
                entry("Export…", Message::OpenExport(*tab)),
            ];
            if let Some((link, _)) = app.cell_key(*tab, *row, *col) {
                items.insert(
                    0,
                    entry(
                        format!("Show referenced row ({})", link.fk.ref_table),
                        Message::PeekCell {
                            tab: *tab,
                            row: *row,
                            col: *col,
                        },
                    ),
                );
            }
            if app
                .selection_block(*tab)
                .is_some_and(|b| b.rows.len() * b.cols.len() > 1)
            {
                items.insert(1, entry("Copy selection (TSV)", Message::CopyBlock(*tab)));
            }
            if app.data_tab(*tab).is_some() {
                let show = Message::Do(Action::ShowRelations(*tab, *row));
                items.extend([Item::Separator, entry("Show relations", show)]);
            }
            if app.can_change_rows(*tab) {
                items.extend([
                    Item::Separator,
                    entry("Edit row…", Message::Do(Action::EditRow(*tab, *row))),
                    entry(
                        "Duplicate row…",
                        Message::Do(Action::DuplicateRow(*tab, *row)),
                    ),
                    entry("Delete row", Message::Do(Action::DeleteRow(*tab, *row))),
                ]);
            }
            items
        }
    }
}

pub(super) fn popup_menu<'a>(app: &'a App, open: &'a OpenMenu) -> Element<'a, Message> {
    let items = menu_items(app, &open.menu);
    if items.is_empty() {
        return space().into();
    }
    // Keep the menu inside the window.
    let bounds = app.pointer.bounds();
    let x = open.at.x.min(bounds.width - MENU_WIDTH - 4.0).max(0.0);
    let y = menu_top(open.at.y, &items, bounds.height);

    // Left and Right go to the menus next to this one in the menu bar.
    let title = open_title(app);
    let beside = title.map(|i| {
        let to = |i: usize| {
            let i = i % MENU_BAR.len();
            Message::MoveToMenu {
                menu: MENU_BAR[i].1.clone(),
                at: below_title(i),
                focus: true,
            }
        };
        focus::Beside {
            left: to(i + MENU_BAR.len() - 1),
            right: to(i + 1),
        }
    });

    // Every submenu has a layer, open or not, so that none gets the focus of
    // another: widget state goes by position.
    let mut submenus = Vec::new();
    let mut top = y;
    for item in &items {
        if let Item::Submenu(_, menu) = item {
            submenus.push(match open.submenu.as_ref().filter(|s| s.menu == *menu) {
                Some(sub) => {
                    let items = menu_items(app, menu);
                    // On the right, or on the left when only that has room.
                    let left = x - MENU_WIDTH;
                    let right = x + MENU_WIDTH;
                    let x = if right + MENU_WIDTH > bounds.width && left >= 0.0 {
                        left
                    } else {
                        right.min(bounds.width - MENU_WIDTH).max(0.0)
                    };
                    let y = menu_top(top, &items, bounds.height);
                    let list = MenuList {
                        focus: sub.focus,
                        is_submenu: true,
                        beside: beside.clone(),
                        ..MenuList::default()
                    };
                    let list = menu_list(items, list);
                    menu_box(app, list, Point::new(x, y), sub.opened)
                }
                None => space().into(),
            });
        }
        top += item.height();
    }
    let list = MenuList {
        opened: open.submenu.as_ref().map(|s| &s.menu),
        over_other: open.over.is_some(),
        focus: open.focus,
        is_submenu: false,
        beside,
        number: title.map_or(0, |i| i as u64 + 1),
    };
    let menu = menu_box(app, menu_list(items, list), Point::new(x, y), open.opened);
    // The menu bar stays free, to go to another menu with the mouse.
    let free = title.map_or(0.0, |_| MENU_BAR_HEIGHT);
    menu_layer(free, std::iter::once(menu).chain(submenus))
}

/// Where the top of a menu goes, so that it stays inside the window.
fn menu_top(wanted: f32, items: &[Item], window: f32) -> f32 {
    let height: f32 = items.iter().map(Item::height).sum::<f32>() + 10.0;
    wanted.min(window - height - 4.0).max(0.0)
}

/// The panel of a menu, which pops open: it grows from 96% and drops a few
/// pixels.
fn menu_box<'a>(
    app: &App,
    list: Element<'a, Message>,
    at: Point,
    opened: Instant,
) -> Element<'a, Message> {
    let menu = container(list)
        .padding(4)
        .width(MENU_WIDTH)
        .style(style::popup);
    // `opaque`: a click on a separator or on an entry that can't be chosen
    // does nothing, instead of closing the menu.
    let menu = opaque(menu);
    let shown = app.motion.progress(Some(opened), 160);
    let menu = float(menu)
        .scale(anim::lerp(0.96, 1.0, shown))
        .translate(move |_, _| Vector::new(0.0, anim::lerp(-8.0, 0.0, shown)));
    pin(menu).x(at.x).y(at.y).into()
}

/// Puts a popup menu and its submenus over the rest of the UI; a click next
/// to them closes them. The mouse still reaches the top `free` pixels.
fn menu_layer<'a>(
    free: f32,
    menus: impl IntoIterator<Item = Element<'a, Message>>,
) -> Element<'a, Message> {
    let below = mouse_area(space().width(Fill).height(Fill))
        .on_press(Message::CloseMenu)
        .on_right_press(Message::CloseMenu);
    let below = column![space().height(free), below];
    focus::trap(stack(std::iter::once(below.into()).chain(menus)))
}

/// What a list of menu entries has to know besides its entries.
#[derive(Default)]
struct MenuList<'a> {
    /// The submenu that is open next to it.
    opened: Option<&'a Menu>,
    /// The mouse is on an entry that does not lead to a submenu.
    over_other: bool,
    /// Opened with the keyboard.
    focus: bool,
    is_submenu: bool,
    beside: Option<focus::Beside<Message>>,
    /// Which menu of the menu bar it is.
    number: u64,
}

/// The entries of a popup menu; the arrow keys and Enter work too.
fn menu_list<'a>(items: Vec<Item>, this: MenuList<'_>) -> Element<'a, Message> {
    let opened = this.opened;
    // With a check mark somewhere, every entry leaves room for one, so that
    // the labels line up.
    let marks = items.iter().any(|i| matches!(i, Item::Check(..)));
    let in_submenu = opened.is_some();
    let has_submenu = items.iter().any(|i| matches!(i, Item::Submenu(..)));
    // Next to a submenu's entry, the others tell when the mouse is on them.
    let tell = |index| has_submenu.then_some(index);
    // Only the first entry that can be chosen starts with the focus.
    let mut focus = this.focus;
    let list = column((0..).zip(items).map(|(index, item)| match item {
        Item::Entry(label, message) => {
            let first = message.is_some() && std::mem::take(&mut focus);
            let label = mark(marks.then_some(false), label);
            menu_entry(label, message, first, in_submenu, tell(index))
        }
        Item::Check(label, on, message) => {
            let first = message.is_some() && std::mem::take(&mut focus);
            menu_entry(
                mark(Some(on), label),
                message,
                first,
                in_submenu,
                tell(index),
            )
        }
        Item::Connection(kind) => {
            let label = row![driver_icon(kind), text(kind.label())]
                .spacing(8)
                .align_y(Alignment::Center);
            let message = Message::Do(Action::NewConnection(kind));
            let first = std::mem::take(&mut focus);
            menu_entry(label.into(), Some(message), first, in_submenu, tell(index))
        }
        Item::Submenu(label, menu) => {
            let lit = opened == Some(&menu) && !this.over_other;
            let first = std::mem::take(&mut focus);
            submenu_entry(
                mark(marks.then_some(false), label),
                menu,
                lit,
                first,
                in_submenu,
            )
        }
        Item::Separator => container(rule::horizontal(1)).padding([4, 4]).into(),
    }));
    let back = this.is_submenu.then_some(Message::CloseSubmenu);
    focus::menu(list, back, this.beside, this.number)
}

/// The label of a menu entry. `on`: whether there is a check mark, or `None`
/// for no room for one.
fn mark<'a>(on: Option<bool>, label: String) -> Element<'a, Message> {
    let mark = on.map(|on| text(if on { "✔" } else { "" }).width(18));
    row![mark, text(label)].into()
}

fn menu_button<'a>(label: Element<'a, Message>) -> button::Button<'a, Message> {
    button(container(label).center_y(Fill))
        .width(Fill)
        .height(MENU_ITEM_HEIGHT)
        .padding([0, 10])
        .style(style::flat)
}

/// An entry that sends `message`. With `tell_over` it also tells, as the entry
/// with that index, when the mouse is on it.
fn menu_entry<'a>(
    label: Element<'a, Message>,
    message: Option<Message>,
    starts_focused: bool,
    in_submenu: bool,
    tell_over: Option<usize>,
) -> Element<'a, Message> {
    let entry = menu_button(label).on_press_maybe(message.clone());
    match message {
        Some(m) => {
            let entry = match tell_over {
                Some(index) => mouse_area(entry)
                    .on_enter(Message::OverMenuEntry { index, on: true })
                    .on_exit(Message::OverMenuEntry { index, on: false })
                    .into(),
                None => Element::from(entry),
            };
            focus::entry(entry, m, starts_focused, in_submenu)
        }
        None => entry.into(),
    }
}

/// An entry that opens `menu`, also when the mouse comes over it. With `lit` it
/// is lit without the mouse on it: that menu is open, and the mouse is not on
/// another entry next to this one.
fn submenu_entry<'a>(
    label: Element<'a, Message>,
    menu: Menu,
    lit: bool,
    starts_focused: bool,
    in_submenu: bool,
) -> Element<'a, Message> {
    let open = |focus| Message::OpenSubmenu {
        menu: menu.clone(),
        focus,
    };
    let arrow = anim::arrow(0.0);
    let label = row![label, space().width(Fill), arrow].align_y(Alignment::Center);
    let entry = menu_button(label.into())
        .style(move |theme, status| {
            let status = if lit { button::Status::Hovered } else { status };
            style::flat(theme, status)
        })
        .on_press(open(false));
    // Moving counts too: the mouse can be on it already when a key closes the
    // submenu, or opens this menu.
    let over = Message::HoverSubmenu(menu.clone());
    let entry = mouse_area(entry)
        .on_enter(over.clone())
        .on_move(move |_| over.clone());
    focus::submenu_entry(entry, open(true), starts_focused, in_submenu)
}

#[cfg(test)]
mod tests {
    use iced::keyboard::key::Named;
    use iced_test::simulator;

    use super::super::tests::keys_over_a_dialog;
    use super::*;

    /// The messages a menu with a disabled first entry sends for these keys.
    fn menu_keys(keys: &[Named]) -> Vec<Message> {
        let items = vec![
            Item::Entry("Disabled".into(), None),
            entry(
                "MySQL",
                Message::Do(Action::NewConnection(DriverKind::MySql)),
            ),
            Item::Separator,
            entry(
                "MariaDB",
                Message::Do(Action::NewConnection(DriverKind::MariaDb)),
            ),
        ];
        let mut ui = simulator(menu_list(items, MenuList::default()));
        for key in keys {
            ui.tap_key(*key);
        }
        ui.into_messages().collect()
    }

    #[test]
    fn arrow_down_and_enter_choose_the_first_enabled_menu_entry() {
        assert!(matches!(
            menu_keys(&[Named::ArrowDown, Named::Enter])[..],
            [Message::Do(Action::NewConnection(DriverKind::MySql))]
        ));
    }

    #[test]
    fn keys_do_not_reach_what_is_below_a_menu() {
        let menu = menu_list(
            vec![entry("Quit", Message::CloseRequested)],
            MenuList::default(),
        );
        let sent = keys_over_a_dialog(menu_layer(0.0, [menu]));
        assert!(sent.is_empty(), "{sent:?}");
    }

    #[test]
    fn arrow_up_wraps_to_the_last_menu_entry() {
        assert!(matches!(
            menu_keys(&[Named::ArrowUp, Named::Enter])[..],
            [Message::Do(Action::NewConnection(DriverKind::MariaDb))]
        ));
    }
}
