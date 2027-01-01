//! The question before all rows of a very large table go to the clipboard.

use std::sync::Arc;

use crate::window::Window;
use datadam::app::{
    Action, App, Clause, ClauseEdit, ConnStatus, LargeCopy, LargeCopyMessage, Message,
    PendingDiscard,
};
use datadam::ui::export_dialog::{ExportMessage, Scope};
use datadam::worker::{Response, TabId};
use datadam_core::domain::export::Format;
use datadam_core::domain::{
    Cell, ColumnMeta, ConnId, ConnectionConfig, Dialect, DriverKind, ResultSet, Script, ServerInfo,
    TableInfo, TableKind,
};
use datadam_core::testing::script;
use datadam_core::usecase::export_all::Exported;
use iced::keyboard::key::Named;
use iced::widget::text_editor::{Action as Edit, Edit as Change};
use iced::{Point, Theme};

const SIZE: (f32, f32) = (1280.0, 800.0);
const TITLE: &str = "Copy all rows?";
const MEMORY: &str = "They all go through the memory of this computer to the clipboard. \
                      Export… to a file is lighter.";

fn rows(n: usize) -> ResultSet {
    ResultSet {
        columns: vec![ColumnMeta {
            name: "id".into(),
            type_name: "INT".into(),
            origin: None,
        }],
        rows: (0..n)
            .map(|i| vec![Cell::Text(i.to_string())])
            .collect::<Vec<_>>()
            .into(),
        ..ResultSet::default()
    }
}

fn answer(app: &mut App, tab: TabId, sql: &str, n: usize) {
    let table = (Dialect::MySql, 200);
    let _ = app.update(crate::window::table_done(
        tab,
        table,
        sql,
        Ok(vec![rows(n)]),
    ));
}

/// A connected app that knows about how many rows `shop.orders` has.
fn app(name: &str, estimate: Option<u64>) -> (App, ConnId) {
    let mut app = crate::window::app_with(datadam_core::testing::ports());
    app.motion.enabled = false;
    let mut cfg = ConnectionConfig::new(DriverKind::MariaDb);
    cfg.name = name.into();
    let conn = cfg.id;
    app.config.upsert(cfg);
    let info = ServerInfo {
        version: "11.4.5-MariaDB".into(),
        flavor: DriverKind::MariaDb,
    };
    let _ = app.update(Message::Worker(Response::Connected(conn, Ok(info))));
    let orders = TableInfo {
        name: "orders".into(),
        kind: TableKind::Table,
        engine: None,
        rows_estimate: estimate,
        comment: String::new(),
    };
    let tables = Response::Tables(conn, "shop".into(), Ok(vec![orders]));
    let _ = app.update(Message::Worker(tables));
    (app, conn)
}

/// With the table in a tab, which shows the first 200 rows.
fn table(name: &str, estimate: Option<u64>) -> (App, TabId) {
    let (mut app, conn) = app(name, estimate);
    let _ = app.update(Message::Do(Action::OpenData {
        conn,
        database: "shop".into(),
        table: "orders".into(),
    }));
    let tab = app.active_tab.unwrap();
    answer(
        &mut app,
        tab,
        "SELECT * FROM `shop`.`orders` LIMIT 200",
        200,
    );
    app.toasts.clear();
    (app, tab)
}

fn asking() -> (Window, TabId) {
    let (mut app, tab) = table("Shop", Some(400_000));
    let _ = app.update(Message::CopyResult(tab));
    assert!(app.large_copy.is_some());
    (Window::new(app, SIZE), tab)
}

fn copies(app: &App, tab: TabId) -> bool {
    app.tab(tab).is_some_and(|t| t.kind.is_busy())
}

/// The text on the clipboard is made with the answer.
fn finish(app: &mut App, tab: TabId) -> String {
    let _ = app.update(Message::Worker(Response::Exported {
        tab,
        sql: Script::empty(Dialect::MySql),
        copy: Some(1),
        result: Ok(Exported {
            rows: 400_000,
            path: None,
            text: "id".into(),
            chars: 2,
            speed: Default::default(),
        }),
        lost_session: false,
        in_transaction: None,
    }));
    app.toasts.last().unwrap().title.clone()
}

#[test]
fn only_a_table_that_is_known_to_be_very_large_is_asked_about() {
    for (estimate, asks) in [
        (None, false),
        (Some(1204), false),
        (Some(100_000), false),
        (Some(100_001), true),
    ] {
        let (mut app, tab) = table("Shop", estimate);
        let _ = app.update(Message::CopyResult(tab));
        assert_eq!(app.large_copy.is_some(), asks, "{estimate:?}");
        assert_eq!(copies(&app, tab), !asks, "{estimate:?}");
        assert_eq!(app.modal_open(), asks);
    }
}

#[test]
fn it_says_how_many_rows_and_what_is_lighter() {
    let (window, _) = asking();
    let texts = window.texts();
    for text in [TITLE, "About 400,000 rows of", "shop.orders", MEMORY] {
        assert!(texts.iter().any(|t| t == text), "{text}: {texts:?}");
    }
}

fn write_filter(app: &mut App, tab: TabId, filter: &str) {
    let paste = Edit::Edit(Change::Paste(Arc::new(filter.into())));
    let _ = app.update(Message::Clause {
        tab,
        clause: Clause::Where,
        edit: ClauseEdit::Do(paste),
    });
}

#[test]
fn with_a_filter_it_is_at_most_that_many() {
    let (mut app, tab) = table("Shop", Some(400_000));
    write_filter(&mut app, tab, "id > 5");
    // Only typed: the copy is still of the whole table.
    let _ = app.update(Message::CopyResult(tab));
    assert!(!app.large_copy.as_ref().unwrap().filtered);
    let _ = app.update(Message::LargeCopy(LargeCopyMessage::Cancel));

    let _ = app.update(Message::Do(Action::ReloadData(tab)));
    let sql = "SELECT * FROM `shop`.`orders` WHERE id > 5 LIMIT 200";
    answer(&mut app, tab, sql, 200);
    let _ = app.update(Message::CopyResult(tab));
    let texts = Window::new(app, SIZE).texts();
    let text = "Up to about 400,000 rows of";
    assert!(texts.iter().any(|t| t == text), "{texts:?}");
}

/// Then there is only what is loaded to copy.
#[test]
fn without_a_connection_there_is_no_question() {
    let (mut app, tab) = table("Shop", Some(400_000));
    let conn = app.tab(tab).unwrap().conn;
    app.conns.get_mut(&conn).unwrap().status = ConnStatus::Disconnected;
    let _ = app.update(Message::CopyResult(tab));
    assert!(app.large_copy.is_none());
}

#[test]
fn enter_and_escape_cancel_until_tab_moves_the_focus() {
    use Named::{ArrowLeft, Enter, Escape, Space, Tab};
    for (keys, agrees) in [
        (&[Enter][..], false),
        (&[Space], false),
        (&[Escape], false),
        (&[Tab, Enter], true),
        (&[ArrowLeft, Space], true),
        (&[Tab, Tab, Enter], false),
        (&[Tab, Escape], false),
    ] {
        let (mut window, tab) = asking();
        for key in keys {
            match key {
                // The app hears it from the system, not from a widget.
                Escape => drop(window.app.update(Message::Escape)),
                key => window.key(*key),
            }
        }
        assert!(window.app.large_copy.is_none(), "{keys:?}");
        assert_eq!(copies(&window.app, tab), agrees, "{keys:?}");
    }
    for (button, agrees) in [("Copy all", true), ("Cancel", false)] {
        let (mut window, tab) = asking();
        let at = window.visible_all(button).pop().expect("the button");
        window.click_at(at.center());
        assert!(window.app.large_copy.is_none(), "{button}");
        assert_eq!(copies(&window.app, tab), agrees, "{button}");
    }
    let (mut window, tab) = asking();
    let _ = window
        .app
        .update(Message::LargeCopy(LargeCopyMessage::Confirm));
    assert_eq!(finish(&mut window.app, tab), "Copied to clipboard");
}

#[test]
fn copying_from_the_export_window_asks_too() {
    let (mut app, tab) = table("Shop", Some(400_000));
    let _ = app.update(Message::OpenExport(tab));
    let _ = app.update(Message::Export(ExportMessage::Format(Format::Json)));
    let _ = app.update(Message::Export(ExportMessage::Copy));
    assert!(app.large_copy.is_some() && !copies(&app, tab));

    // Saving is one click away after Cancel, with all that was chosen.
    let _ = app.update(Message::Escape);
    assert!(app.large_copy.is_none());
    let dialog = app.export_dialog.as_ref().expect("still open");
    assert_eq!(dialog.format, Format::Json);

    let _ = app.update(Message::Export(ExportMessage::Copy));
    let mut window = Window::new(app, SIZE);
    assert!(window.shows(TITLE));
    for key in [Named::Tab, Named::Enter] {
        window.key(key);
    }
    assert!(window.app.export_dialog.is_none() && window.app.large_copy.is_none());
    assert!(copies(&window.app, tab));
}

#[test]
fn a_selection_or_rows_that_are_all_there_need_no_question() {
    let (mut app, tab) = table("Shop", Some(400_000));
    for message in [
        Message::CellPress {
            tab,
            row: 0,
            col: 0,
        },
        Message::MouseReleased,
        Message::CopySelection,
        Message::OpenExport(tab),
    ] {
        let _ = app.update(message);
        assert!(app.large_copy.is_none());
    }
    assert_eq!(app.export_dialog.as_ref().unwrap().scope, Scope::Selection);
    let _ = app.update(Message::Export(ExportMessage::Copy));
    assert!(app.large_copy.is_none());

    // Fewer rows than the limit: the filter gave no more.
    let _ = app.update(Message::Do(Action::ReloadData(tab)));
    answer(&mut app, tab, "SELECT * FROM `shop`.`orders` LIMIT 200", 3);
    let _ = app.update(Message::CopyResult(tab));
    assert!(app.large_copy.is_none());

    // Whoever wrote the query of an SQL tab knows what it asks.
    let conn = app.tab(tab).unwrap().conn;
    let sql = "SELECT * FROM shop.orders";
    let _ = app.update(Message::Do(Action::OpenSql {
        conn,
        database: None,
        sql: sql.into(),
    }));
    let tab = app.active_tab.unwrap();
    let _ = crate::window::run_sql(&mut app, tab, true);
    let mut first = rows(1000);
    first.truncated = true;
    let done = Response::QueryDone {
        tab,
        sql: script(Dialect::MySql, sql),
        result: Ok(vec![first].into()),
        lost_session: false,
        in_transaction: Some(false),
        session_database: None,
    };
    let _ = app.update(Message::Worker(done));
    let _ = app.update(Message::CopyResult(tab));
    assert!(app.large_copy.is_none() && copies(&app, tab));
}

#[test]
fn the_answer_is_only_for_what_was_asked() {
    let (mut window, tab) = asking();
    let _ = window.app.update(Message::Do(Action::CloseTab(tab)));
    assert!(window.app.large_copy.is_none(), "the tab is gone");
    let _ = window
        .app
        .update(Message::LargeCopy(LargeCopyMessage::Confirm));

    // Another filter was still on its way.
    let (mut window, tab) = asking();
    let _ = window.app.update(Message::Do(Action::ReloadData(tab)));
    let other = "SELECT * FROM `shop`.`orders` WHERE id > 5 LIMIT 200";
    answer(&mut window.app, tab, other, 200);
    assert!(window.app.large_copy.is_none(), "other rows");
    let _ = window
        .app
        .update(Message::LargeCopy(LargeCopyMessage::Confirm));
    assert!(!copies(&window.app, tab));

    // Another tab in front changes nothing about it.
    let (mut window, tab) = asking();
    let asked: LargeCopy = window.app.large_copy.clone().unwrap();
    assert_eq!(asked.tab, tab);
    let conn = window.app.tab(tab).unwrap().conn;
    let _ = window.app.update(Message::Do(Action::OpenData {
        conn,
        database: "shop".into(),
        table: "other".into(),
    }));
    let other = window.app.active_tab.unwrap();
    let _ = window
        .app
        .update(Message::LargeCopy(LargeCopyMessage::Confirm));
    assert!(copies(&window.app, tab));
    assert!(copies(&window.app, other), "that one only loads");
}

#[test]
fn asked_again_it_starts_on_cancel_again() {
    let (mut window, tab) = asking();
    window.key(Named::Tab);
    let _ = window.app.update(Message::Escape);
    let _ = window.app.update(Message::CopyResult(tab));
    window.key(Named::Enter);
    assert!(window.app.large_copy.is_none() && !copies(&window.app, tab));
}

#[test]
fn quitting_can_still_be_asked_above_it() {
    let (mut window, _) = asking();
    window.key(Named::Tab);
    window.app.confirm_discard = Some(PendingDiscard::Quit);
    window.app.questions_asked += 1;
    window.key(Named::Enter);
    assert!(window.app.confirm_discard.is_none(), "Cancel had the focus");
    assert!(window.app.large_copy.is_some());
}

#[test]
fn a_very_long_name_breaks_inside_the_question() {
    let (mut app, tab) = table(&"x".repeat(175), Some(400_000));
    let _ = app.update(Message::CopyResult(tab));
    let mut window = Window::new(app, SIZE);
    let cancel = window.bounds("Cancel").expect("the button");
    let edge = SIZE.0 / 2.0 + 280.0 + 24.0;
    let next_to = iced::Rectangle {
        x: edge,
        y: cancel.y - 100.0,
        width: 200.0,
        height: 90.0,
    };
    assert!(Point::new(edge, cancel.y).x > cancel.x + cancel.width);
    let pixels = window.pixels(&Theme::Light, 1.0).part(next_to);
    for row in pixels.chunks(next_to.width as usize) {
        assert!(row.iter().all(|p| *p == row[0]));
    }
}
