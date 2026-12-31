//! View → Monospaced table font: a result in the font of the SQL.

mod window;

use datadam::app::{Action, Menu, Message};
use datadam::worker::Response;
use datadam_core::domain::{Cell, ColumnMeta, ConnectionConfig, Dialect, DriverKind, ResultSet};
use datadam_core::testing::script;
use iced::Point;
use window::{Window, app_with};

const ENTRY: &str = "Monospaced table font";
const NARROW: &str = "iiiiiiiiii";
const WIDE: &str = "WWWWWWWWWW";
/// Fits in the widest column.
const LONG: &str = "0123456789012345678901234567890123456789";
/// Wider than the values below it.
const LONG_NAME: &str = "number_of_orders_in_the_last_month";

fn window() -> Window {
    let mut app = app_with(datadam_core::testing::ports());
    app.motion.enabled = false;
    let mut c = ConnectionConfig::new(DriverKind::MySql);
    c.password = "secret".into();
    let conn = c.id;
    app.config.upsert(c);
    let _ = app.update(Message::Do(Action::OpenSql {
        conn,
        database: None,
        sql: "SELECT 1".into(),
    }));
    let tab = app.active_tab.unwrap();
    let column = |name: &str| ColumnMeta {
        name: name.into(),
        type_name: "text".into(),
        origin: None,
    };
    let row = |s: &str| vec![Cell::Text(s.into()), Cell::Null, Cell::Null];
    let result = ResultSet {
        columns: ["value", "next", LONG_NAME].map(column).into(),
        rows: [NARROW, WIDE, LONG].map(row).to_vec().into(),
        ..ResultSet::default()
    };
    let _ = app.update(Message::Worker(Response::QueryDone {
        tab,
        sql: script(Dialect::MySql, "SELECT 1"),
        result: Ok(vec![result].into()),
        lost_session: false,
        in_transaction: Some(false),
        session_database: None,
    }));
    Window::new(app, (1200.0, 700.0))
}

fn choose(window: &mut Window) {
    let at = Point::new(100.0, 30.0);
    let _ = window.app.update(Message::ShowMenuAt(Menu::View, at));
    window.click(ENTRY);
    assert!(window.app.menu.is_none(), "the menu closes");
}

fn width(window: &mut Window, text: &str) -> f32 {
    window
        .visible(text)
        .unwrap_or_else(|| panic!("{text}"))
        .width
}

#[test]
fn the_view_menu_switches_the_font_of_the_table() {
    let mut window = window();
    let (narrow, name) = (width(&mut window, NARROW), width(&mut window, "value"));
    assert!(narrow < width(&mut window, WIDE), "off at first");

    choose(&mut window);
    let same = width(&mut window, NARROW) - width(&mut window, WIDE);
    assert!(same.abs() < 0.1, "every character is as wide");
    let per_character = |window: &mut Window, s: &str| width(window, s) / s.len() as f32;
    let header = per_character(&mut window, "value") - per_character(&mut window, "next");
    assert!(header.abs() < 0.1, "in the header too");

    choose(&mut window);
    assert_eq!(width(&mut window, NARROW), narrow, "off again");
    assert_eq!(width(&mut window, "value"), name, "off again");
}

/// The characters are a little wider than the column was made for.
#[test]
fn a_column_is_wide_enough_for_the_monospaced_font() {
    let mut window = window();
    let before = window.visible("next").unwrap().x;
    choose(&mut window);
    let value = window.bounds(LONG).unwrap();
    let next = window.visible("next").unwrap().x;
    assert!(next > before, "the column grows with its values");
    assert!(value.x + value.width <= next - 12.0, "nothing is cut off");
}

#[test]
fn a_column_is_wide_enough_for_its_monospaced_name() {
    let mut window = window();
    choose(&mut window);
    let character = width(&mut window, "next") / 4.0;
    let all = character * LONG_NAME.len() as f32;
    let shown = width(&mut window, LONG_NAME);
    assert!(shown > all - 0.5, "nothing is cut off: {shown} of {all}");
}
