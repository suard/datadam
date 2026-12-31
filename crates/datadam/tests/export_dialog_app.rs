//! The look of the export dialog: it only asks what there is to choose, and
//! stays where it is whatever the user picks.

mod window;

use datadam::app::{Action, App, Message};
use datadam::ui::export_dialog::{ExportMessage, Scope};
use datadam::worker::Response;
use datadam_core::domain::export::{Block, Format};
use datadam_core::domain::{Cell, ColumnMeta, ConnectionConfig, DriverKind, ResultSet};
use datadam_core::ports::Database;
use datadam_core::testing::FakeDatabase;
use iced::Rectangle;
use window::Window;

/// The export dialog of a table with `rows` rows, in the smallest window that
/// the app can have.
fn open(rows: usize, selection: Option<Block>) -> Window {
    let mut app = App::new(datadam_core::testing::ports());
    app.motion.enabled = false;
    let config = ConnectionConfig::new(DriverKind::MySql);
    let conn = config.id;
    app.config.upsert(config);
    let info = FakeDatabase::with_flavor(DriverKind::MySql)
        .server_info()
        .clone();
    let _ = app.update(Message::Worker(Response::Connected(conn, Ok(info))));
    let _ = app.update(Message::Do(Action::OpenData {
        conn,
        database: "shop".into(),
        table: "item".into(),
    }));
    let tab = app.active_tab.unwrap();
    let column = |name: &str, kind: &str| ColumnMeta {
        name: name.into(),
        type_name: kind.into(),
        origin: None,
    };
    let row = |n: usize| vec![Cell::Text(n.to_string()), Cell::Text(format!("Item {n}"))];
    let result = ResultSet {
        columns: vec![column("id", "INT"), column("name", "VARCHAR")],
        rows: (1..=rows).map(row).collect(),
        truncated: false,
        affected_rows: 0,
        last_insert_id: None,
        elapsed: Default::default(),
    };
    let sql = DriverKind::MySql
        .dialect()
        .select_table("shop", "item", "", "", 200);
    let _ = app.update(Message::Worker(Response::QueryDone {
        tab,
        sql,
        result: Ok(vec![result]),
        lost_session: false,
        in_transaction: None,
        session_database: None,
    }));
    let _ = app.update(Message::OpenExport(tab));
    let dialog = app.export_dialog.as_mut().expect("export dialog");
    if selection.is_some() {
        dialog.scope = Scope::Selection;
        dialog.selection = selection;
    }
    Window::new(app, (800.0, 500.0))
}

#[test]
fn it_only_asks_which_rows_when_some_are_selected() {
    let asks = |window: &Window| {
        let texts = window.texts();
        texts.iter().any(|t| t.starts_with("Selection"))
    };
    let window = open(3, None);
    assert!(!asks(&window) && window.shows("All (3 rows)"));
    assert!(window.shows("Copy all"));

    let some = Block {
        rows: 0..2,
        cols: 0..1,
    };
    let mut window = open(3, Some(some));
    assert!(asks(&window) && window.shows("Copy selection"));
    window.click("All (3 rows)");
    assert!(asks(&window) && window.shows("Copy all"));
}

#[test]
fn nothing_moves_when_the_format_changes() {
    let mut window = open(3, None);
    let places = |window: &Window| -> Vec<Rectangle> {
        [
            "CSV",
            "HTML",
            "Preview, first rows",
            "Compress (.gz)",
            "Save…",
        ]
        .map(|label| window.bounds(label).unwrap_or_else(|| panic!("no {label}")))
        .into()
    };
    let before = places(&window);
    let all = Rectangle::with_size(window.size);
    assert!(before.iter().all(|b| b.is_within(&all)), "{before:?}");
    for format in Format::ALL {
        window.click(format.label());
        assert_eq!(window.app.export_dialog.as_ref().unwrap().format, format);
        assert_eq!(places(&window), before, "{format:?}");
        assert_eq!(window.shows("Insert into"), format == Format::SqlInsert);
        assert_eq!(
            window.shows("Column names as first line"),
            format.header_optional()
        );
    }
}

#[test]
fn compressing_is_a_click_and_off_at_first() {
    let mut window = open(3, None);
    let compress = |window: &Window| window.app.export_dialog.as_ref().unwrap().compress;
    assert!(!compress(&window));
    window.click("Compress (.gz)");
    assert!(compress(&window));
    let sent = window.sent.last();
    assert!(matches!(
        sent,
        Some(Message::Export(ExportMessage::Compress(true)))
    ));
}
