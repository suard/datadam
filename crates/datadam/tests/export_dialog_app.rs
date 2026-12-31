//! The look of the export dialog: it only asks what there is to choose, and
//! stays where it is whatever the user picks.

mod window;

use datadam::app::{Action, Message};
use datadam::ui::export_dialog::{ExportMessage, Scope};
use datadam_core::domain::export::{Block, Format};
use datadam_core::domain::{Cell, Dialect, DriverKind, ResultSet};
use datadam_core::testing::{column_meta, ports};
use iced::Rectangle;
use window::{Window, app_with, connected, query_done, table_done, wait_for};

fn result(rows: usize) -> ResultSet {
    let row = |n: usize| vec![Cell::Text(n.to_string()), Cell::Text(format!("Item {n}"))];
    ResultSet {
        columns: vec![column_meta("id", "INT"), column_meta("name", "VARCHAR")],
        rows: (1..=rows).map(row).collect::<Vec<_>>().into(),
        ..ResultSet::default()
    }
}

/// The export dialog of a table with `rows` rows, in the smallest window that
/// the app can have.
fn open(rows: usize, selection: Option<Block>) -> Window {
    let mut app = app_with(ports());
    app.motion.enabled = false;
    let conn = connected(&mut app, DriverKind::MySql);
    let _ = app.update(Message::Do(Action::OpenData {
        conn,
        database: "shop".into(),
        table: "item".into(),
    }));
    let tab = app.active_tab.unwrap();
    let sql = Dialect::MySql.select_table("shop", "item", "", "", 200);
    let of = (Dialect::MySql, 200);
    let _ = app.update(table_done(tab, of, &sql, Ok(vec![result(rows)])));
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

/// Of several results it takes the one in view.
#[test]
fn it_is_about_the_result_in_view() {
    let mut app = app_with(ports());
    app.motion.enabled = false;
    let conn = connected(&mut app, DriverKind::MySql);
    let _ = app.update(Message::Do(Action::OpenSql {
        conn,
        database: None,
        sql: "SELECT 1".into(),
    }));
    let tab = app.active_tab.unwrap();
    let results = vec![result(1), result(3)];
    let _ = app.update(query_done(tab, "SELECT 1", Ok(results)));
    let mut window = Window::new(app, (800.0, 500.0));
    for (i, all) in ["All (1 row)", "All (3 rows)"].into_iter().enumerate() {
        wait_for(window.update(Message::SelectResult(tab, i)));
        wait_for(window.update(Message::OpenExport(tab)));
        assert!(window.shows(all) && window.shows("Copy all"), "{all}");
        wait_for(window.update(Message::Export(ExportMessage::Cancel)));
    }
}
