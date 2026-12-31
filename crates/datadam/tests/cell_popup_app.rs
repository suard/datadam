//! The popup with all of a value: only for one that is not all in its cell.

mod window;

use datadam::app::{Action, Message};
use datadam::worker::Response;
use datadam_core::domain::{
    Cell, ColumnMeta, ColumnOrigin, ConnectionConfig, Dialect, DriverKind, ForeignKey, ResultSet,
    ServerInfo,
};
use datadam_core::testing::script;
use iced::{Event, Theme, mouse};
use window::{Window, app_with};

/// `shop.orders` in the monospaced font, with these values in `ids`.
fn window(values: &[&str], linked: bool) -> Window {
    let mut app = app_with(datadam_core::testing::ports());
    app.motion.enabled = false;
    app.mono_grid = true;
    let mut c = ConnectionConfig::new(DriverKind::MariaDb);
    c.password = "secret".into();
    let conn = c.id;
    app.config.upsert(c);
    let info = ServerInfo {
        version: "11.4.5-MariaDB".into(),
        flavor: DriverKind::MariaDb,
    };
    let _ = app.update(Message::Worker(Response::Connected(conn, Ok(info))));
    let _ = app.update(Message::Do(Action::OpenData {
        conn,
        database: "shop".into(),
        table: "orders".into(),
    }));
    let tab = app.active_tab.unwrap();
    let column = ColumnMeta {
        name: "ids".into(),
        type_name: "text".into(),
        origin: Some(ColumnOrigin {
            database: "shop".into(),
            table: "orders".into(),
            column: "ids".into(),
        }),
    };
    let result = ResultSet {
        columns: vec![column],
        rows: values
            .iter()
            .map(|v| vec![Cell::Text((*v).into())])
            .collect::<Vec<_>>()
            .into(),
        ..ResultSet::default()
    };
    let _ = app.update(Message::Worker(Response::QueryDone {
        tab,
        sql: script(Dialect::MySql, "SELECT * FROM `shop`.`orders`"),
        result: Ok(vec![result].into()),
        lost_session: false,
        in_transaction: None,
        session_database: None,
    }));
    if linked {
        let key = ForeignKey {
            name: "fk_ids".into(),
            table: "orders".into(),
            columns: vec!["ids".into()],
            ref_database: "shop".into(),
            ref_table: "customer".into(),
            ref_columns: vec!["id".into()],
        };
        let round = app.conns[&conn].round;
        let _ = app.update(Message::Worker(Response::ForeignKeys {
            conn,
            round,
            database: "shop".into(),
            result: Ok(vec![key]),
        }));
    }
    assert_eq!(app.links(tab)[0].is_some(), linked);
    Window::new(app, (1200.0, 700.0))
}

/// Whether anything changes in the window while the mouse is on this value.
fn has_popup(window: &mut Window, value: &str) -> bool {
    // Of a long value only the start is there.
    let start: String = value.chars().take(20).collect();
    let cell = window.visible_start(&start).expect("the value");
    window.move_to(cell.center());
    let with_mouse = window.pixels(&Theme::Light, 1.0);
    window.cursor = mouse::Cursor::Unavailable;
    window.send(vec![Event::Mouse(mouse::Event::CursorLeft)]);
    window.pixels(&Theme::Light, 1.0).raw() != with_mouse.raw()
}

#[test]
fn a_value_that_fits_has_no_popup() {
    let ids = "[2264198,2079815,2260024,2264496,2082191]";
    assert_eq!(ids.len(), 41);
    assert!(!has_popup(&mut window(&[ids], false), ids));
}

#[test]
fn a_value_wider_than_its_cell_has_a_popup() {
    let ids = "[2264198,2079815,2260024,2264496,2082191,2264198]";
    assert!(has_popup(&mut window(&[ids], false), ids));
}

/// Few characters, but wide ones. They are in the font of the app, as another
/// font may not be there.
#[test]
fn a_short_value_of_wide_characters_has_a_popup_when_it_is_cut_off() {
    let wide = "W".repeat(40);
    let mut window = window(&[&wide], false);
    window.app.mono_grid = false;
    assert!(has_popup(&mut window, &wide));
}

#[test]
fn the_link_of_a_foreign_key_takes_room_from_the_value() {
    let key = "0123456789".repeat(4);
    assert!(!has_popup(&mut window(&[&key], false), &key));
    assert!(has_popup(&mut window(&[&key], true), &key));
    assert!(!has_popup(&mut window(&["7"], true), "7"));
}

/// Whether its first line fits or not.
#[test]
fn a_value_of_several_lines_has_a_popup() {
    for first in ["short", &"0123456789".repeat(4), &"0123456789".repeat(10)] {
        for linked in [false, true] {
            let value = format!("{first}\nsecond line");
            assert!(has_popup(&mut window(&[&value], linked), first), "{first}");
        }
    }
}
