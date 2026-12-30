//! Copying rows: the text is written in the background, and must be the text
//! of the rows and the moment the user chose.

use std::sync::{Arc, Mutex};

use datadam::app::{Action, App, Menu, Message, TabKind};
use datadam::ui::export_dialog::{ExportMessage, Scope};
use datadam::worker::Response;
use datadam_core::domain::export::{Format, Options};
use datadam_core::domain::{Cell, ColumnMeta, ConnectionConfig, Dialect, DriverKind, ResultSet};
use datadam_core::ports::{Database, Ports};
use datadam_core::testing::{FakeConnector, FakeDatabase, MemoryExports, script};
use datadam_core::usecase::export_all::ExportJob;
use iced::Task;

mod window;
use window::{Window, app_with, run};

/// An app with an SQL tab that shows two rows.
fn app() -> (App, u64) {
    let mut app = app_with(datadam_core::testing::ports());
    let mut c = ConnectionConfig::new(DriverKind::MySql);
    c.password = "secret".into();
    let id = c.id;
    app.config.upsert(c);
    let info = FakeDatabase::with_flavor(DriverKind::MySql)
        .server_info()
        .clone();
    let _ = app.update(Message::Worker(Response::Connected(id, Ok(info))));
    let _ = app.update(Message::Do(Action::OpenSql {
        conn: id,
        database: None,
        sql: String::new(),
    }));
    let tab = app.active_tab.unwrap();
    let col = |n: &str| ColumnMeta {
        name: n.into(),
        type_name: "text".into(),
        origin: None,
    };
    let text = |s: &str| Cell::Text(s.into());
    let _ = app.update(Message::Worker(Response::QueryDone {
        tab,
        sql: script(Dialect::MySql, ""),
        result: Ok(vec![ResultSet {
            columns: vec![col("id"), col("name")],
            rows: vec![vec![text("2"), Cell::Null], vec![text("1"), text("a\tb")]].into(),
            ..ResultSet::default()
        }]),
        lost_session: false,
        in_transaction: None,
        session_database: None,
        goes_on: true,
    }));
    app.toasts.clear();
    (app, tab)
}

/// What is on the clipboard after `task`.
async fn copied(app: &mut App, task: Task<Message>) -> Vec<String> {
    let mut done = run(task).await;
    for message in done.messages {
        done.copied.extend(run(app.update(message)).await.copied);
    }
    done.copied
}

#[tokio::test]
async fn copying_all_rows_has_the_header_and_says_null() {
    let (mut app, tab) = app();
    let task = app.update(Message::CopyResult(tab));
    assert!(app.toasts.is_empty(), "nothing is copied yet");
    assert_eq!(
        copied(&mut app, task).await,
        ["id\tname\n2\tNULL\n1\ta b"],
        "no line break at the end"
    );
    assert_eq!(app.toasts.len(), 1);
    assert!(
        app.toasts[0].body.contains("· 20 characters"),
        "{}",
        app.toasts[0].body
    );
    assert!(app.copied.is_some(), "the button says so");
}

#[tokio::test]
async fn copying_a_selection_has_only_its_cells() {
    let (mut app, _) = app();
    let _ = app.update(Message::SelectAll);
    let task = app.update(Message::CopySelection);
    assert_eq!(copied(&mut app, task).await, ["2\t\n1\ta b\n"]);
}

#[tokio::test]
async fn the_dialog_copies_what_it_shows() {
    let (mut app, tab) = app();
    let _ = app.update(Message::OpenExport(tab));
    for change in [
        ExportMessage::Scope(Scope::All),
        ExportMessage::Format(Format::Csv),
        ExportMessage::Header(false),
    ] {
        let _ = app.update(Message::Export(change));
    }
    let task = app.update(Message::Export(ExportMessage::Copy));
    assert!(app.export_dialog.is_none());
    assert_eq!(copied(&mut app, task).await, ["2,\n1,a\tb\n"]);
}

/// A big copy can be ready after a small one that was asked for later.
#[tokio::test]
async fn a_late_copy_does_not_replace_a_newer_one() {
    let (mut app, tab) = app();
    let late = app.update(Message::CopyResult(tab));
    let newer = app.update(Message::Copy("newer".into(), "Cell".into()));
    assert_eq!(copied(&mut app, newer).await, ["newer"]);
    app.toasts.clear();
    assert!(copied(&mut app, late).await.is_empty());
    assert!(app.toasts.is_empty(), "and does not say that it did");
}

#[tokio::test]
async fn the_menu_of_a_cell_copies_its_value_or_its_row() {
    let (app, tab) = app();
    let mut window = Window::new(app, (1200.0, 700.0));
    for (row, col, entry, expect) in [
        (1, 1, "Copy value", "a\tb"),
        (0, 1, "Copy value", "NULL"),
        (1, 1, "Copy row (TSV)", "1\ta b"),
    ] {
        let menu = Menu::Cell { tab, row, col };
        let _ = window.app.update(Message::ShowMenu(menu));
        window.tasks.clear();
        window.click(entry);
        assert!(window.app.menu.is_none());
        let mut done = Vec::new();
        for task in std::mem::take(&mut window.tasks) {
            done.extend(copied(&mut window.app, task).await);
        }
        assert_eq!(done, [expect], "{entry}");
    }
}

/// The text of the first copy is there last.
#[tokio::test]
async fn a_newer_copy_wins() {
    let (mut app, tab) = app();
    let first = run(app.update(Message::CopyResult(tab))).await;
    let _ = app.update(Message::SelectAll);
    let second = run(app.update(Message::CopySelection)).await;
    let mut copied = Vec::new();
    for message in [second.messages, first.messages].concat() {
        copied.extend(run(app.update(message)).await.copied);
    }
    assert_eq!(copied, ["2\t\n1\ta b\n"]);
    assert_eq!(app.toasts.len(), 1);
    assert!(app.copied.is_none(), "the button of the first says nothing");
}

#[tokio::test]
async fn a_copy_has_the_rows_from_when_it_was_asked_for() {
    let (mut app, tab) = app();
    let task = app.update(Message::CopyResult(tab));
    let sort = app.update(Message::SortColumn(tab, 0));
    for message in run(sort).await.messages {
        let _ = app.update(message);
    }
    let shown = app.update(Message::OpenExport(tab));
    drop(shown);
    let preview = app.export_dialog.as_ref().unwrap().preview.text();
    assert!(preview.starts_with("id,name\n1,"), "sorted: {preview}");
    assert_eq!(copied(&mut app, task).await, ["id\tname\n2\tNULL\n1\ta b"]);
}

const SELECT: &str = "SELECT id FROM t";

/// An app with a connected SQL tab that shows a part of its result: to copy all
/// rows, the query runs again. A test can say if a transaction is open.
async fn partly_loaded(exports: MemoryExports) -> (App, u64, Arc<Mutex<bool>>) {
    let mut db = FakeDatabase::default();
    db.result = ResultSet {
        columns: vec![ColumnMeta {
            name: "id".into(),
            type_name: "INT".into(),
            origin: None,
        }],
        rows: vec![vec![Cell::Text("1".into())], vec![Cell::Text("2".into())]].into(),
        truncated: true,
        ..ResultSet::default()
    };
    let in_transaction = db.in_transaction.clone();
    let mut app = app_with(Ports {
        connector: Arc::new(FakeConnector::to(Arc::new(db))),
        exports: Arc::new(exports),
        ..datadam_core::testing::ports()
    });
    let mut cfg = ConnectionConfig::new(DriverKind::MariaDb);
    cfg.password = "secret".into();
    let conn = cfg.id;
    app.config.upsert(cfg);
    let mut window = Window::new(app, (800.0, 600.0));
    let open = Action::OpenSql {
        conn,
        database: None,
        sql: SELECT.into(),
    };
    window.update(Message::Do(open)).await;
    let tab = window.app.active_tab.unwrap();
    window.update(Message::Run { tab, script: false }).await;
    window.app.toasts.clear();
    (window.app, tab, in_transaction)
}

fn is_busy(app: &App, tab: u64) -> bool {
    app.tab(tab).unwrap().kind.is_busy()
}

fn transaction_is_open(app: &App, tab: u64) -> bool {
    match &app.tab(tab).unwrap().kind {
        TabKind::Sql(s) => s.tx.open,
        _ => panic!("a SQL tab"),
    }
}

#[tokio::test]
async fn a_copy_of_rows_that_are_not_loaded_runs_the_query_again() {
    let (mut app, tab, _) = partly_loaded(MemoryExports::default()).await;
    let all = app.update(Message::CopyResult(tab));
    assert!(is_busy(&app, tab));
    assert_eq!(copied(&mut app, all).await, ["id\n1\n2\n"]);
    assert!(!is_busy(&app, tab));
    assert_eq!(app.toasts.last().unwrap().title, "Copied to clipboard");
}

#[tokio::test]
async fn a_late_copy_of_all_rows_does_not_replace_a_newer_one() {
    let (mut app, tab, in_transaction) = partly_loaded(MemoryExports::default()).await;
    let all = app.update(Message::CopyResult(tab));
    let newer = app.update(Message::Copy("newer".into(), "Cell".into()));
    assert_eq!(copied(&mut app, newer).await, ["newer"]);
    app.toasts.clear();
    assert!(is_busy(&app, tab));
    *in_transaction.lock().unwrap() = true;
    assert!(copied(&mut app, all).await.is_empty());
    assert!(app.toasts.is_empty(), "and does not say that it did");
    assert!(!is_busy(&app, tab), "the query is done all the same");
    assert!(transaction_is_open(&app, tab), "what it left is known");
}

#[tokio::test]
async fn a_copy_of_all_rows_does_not_cancel_a_newer_one() {
    let (mut app, tab, _) = partly_loaded(MemoryExports::default()).await;
    let all = app.update(Message::CopyResult(tab));
    let _ = app.update(Message::SelectAll);
    let newer = app.update(Message::CopySelection);
    // All rows are there first.
    assert!(copied(&mut app, all).await.is_empty());
    assert!(!is_busy(&app, tab));
    assert_eq!(copied(&mut app, newer).await, ["1\n2\n"]);
    assert_eq!(app.toasts.len(), 1);
}

#[tokio::test]
async fn a_copy_of_all_rows_wins_from_an_older_one() {
    let (mut app, tab, _) = partly_loaded(MemoryExports::default()).await;
    let _ = app.update(Message::SelectAll);
    let older = app.update(Message::CopySelection);
    let all = app.update(Message::CopyResult(tab));
    assert!(copied(&mut app, older).await.is_empty());
    assert_eq!(copied(&mut app, all).await, ["id\n1\n2\n"]);
}

#[tokio::test]
async fn an_export_to_a_file_cancels_no_copy() {
    let exports = MemoryExports::default();
    let saved = exports.saved.clone();
    let (mut app, tab, _) = partly_loaded(exports).await;
    let _ = app.update(Message::SelectAll);
    let copy = app.update(Message::CopySelection);
    let path = std::path::PathBuf::from("t.csv");
    let job = ExportJob {
        sql: script(Dialect::MySql, SELECT),
        database: None,
        format: Format::Csv,
        options: Options {
            header: true,
            null: "",
            table: String::new(),
            dialect: Dialect::MySql,
        },
        path: Some(path.clone()),
        written: Arc::default(),
    };
    let export = app.update(Message::ExportTo {
        tab,
        job: Some(Box::new(job)),
    });
    assert!(copied(&mut app, export).await.is_empty());
    assert_eq!(saved.lock().unwrap()[&path], "id\n1\n2\n");
    assert_eq!(copied(&mut app, copy).await, ["1\n2\n"]);
}
