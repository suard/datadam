//! Copying rows: the text is written in the background, and must be the text
//! of the rows and the moment the user chose.

use datadam::app::{Action, App, Menu, Message};
use datadam::ui::export_dialog::{ExportMessage, Scope};
use datadam::worker::Response;
use datadam_core::domain::export::Format;
use datadam_core::domain::{Cell, ColumnMeta, ConnectionConfig, DriverKind, ResultSet};
use datadam_core::ports::Database;
use datadam_core::testing::FakeDatabase;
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
        sql: String::new(),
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
