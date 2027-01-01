//! Copying rows: the text is written in the background, and must be the text
//! of the rows and the moment the user chose.

use std::sync::{Arc, Mutex};
use std::time::Instant;

use datadam::app::{Action, App, Menu, Message, TabKind};
use datadam::ui::export_dialog::{ExportMessage, Scope};
use datadam::worker::Response;
use datadam_core::domain::export::Format;
use datadam_core::domain::{Cell, Dialect, DriverKind, ResultSet};
use datadam_core::error::DbError;
use datadam_core::ports::Ports;
use datadam_core::testing::{FakeConnector, FakeDatabase, MemoryExports, column_meta, csv, script};
use datadam_core::usecase::export_all::{ExportJob, Exported};
use iced::keyboard::key::{NativeCode, Physical};
use iced::keyboard::{self, Modifiers};
use iced::{Event, Point, Task};

use crate::window::{Window, add_connection, app_with, connected, query_done, run};

/// An app with an SQL tab that shows two rows.
fn app() -> (App, u64) {
    let mut app = app_with(datadam_core::testing::ports());
    let id = connected(&mut app, DriverKind::MySql);
    let _ = app.update(Message::Do(Action::OpenSql {
        conn: id,
        database: None,
        sql: String::new(),
    }));
    let tab = app.active_tab.unwrap();
    let col = |n: &str| column_meta(n, "text");
    let text = |s: &str| Cell::Text(s.into());
    let _ = app.update(query_done(
        tab,
        "",
        Ok(vec![ResultSet {
            columns: vec![col("id"), col("name")],
            rows: vec![vec![text("2"), Cell::Null], vec![text("1"), text("a\tb")]].into(),
            ..ResultSet::default()
        }]),
    ));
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
    dropped(&app, "2 rows as TSV, with header");
}

/// It is told that a copy is not on the clipboard.
fn dropped(app: &App, what: &str) {
    assert_eq!(app.toasts.len(), 1);
    let toast = &app.toasts[0];
    assert_eq!(toast.title, "Not on the clipboard");
    let said = format!("{what}. Something else was copied later.");
    assert_eq!(toast.body, said);
    let line = format!("Not on the clipboard: {said}");
    assert!(app.log.iter().any(|l| l.contains(&line)), "{:?}", app.log);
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
    assert!(app.copied.is_none(), "the button of the first says nothing");
    assert_eq!(app.toasts.remove(0).title, "Copied to clipboard");
    dropped(&app, "2 rows as TSV, with header");
}

/// A large text can take a while; asking again must not make it twice at once.
#[tokio::test]
async fn the_same_copy_is_made_once_at_a_time() {
    let (mut app, tab) = app();
    let _ = app.update(Message::SelectAll);
    let first = run(app.update(Message::CopySelection)).await.messages;
    let again = run(app.update(Message::CopySelection)).await.messages;
    assert_eq!((first.len(), again.len()), (1, 0));
    // The other one is newer: the selection has to become the newest again.
    let other = run(app.update(Message::CopyResult(tab))).await.messages;
    let newest = run(app.update(Message::CopySelection)).await.messages;
    assert_eq!((other.len(), newest.len()), (1, 1));
    let mut copied = Vec::new();
    for message in [first, other, newest].concat() {
        copied.extend(run(app.update(message)).await.copied);
    }
    assert_eq!(copied.last().unwrap(), "2\t\n1\ta b\n");
    // It is there: the next one is made.
    let next = run(app.update(Message::CopySelection)).await.messages;
    assert_eq!(next.len(), 1);
}

/// What a field put on the clipboard since is not the selection.
#[tokio::test]
async fn a_copy_is_made_again_after_one_of_a_field() {
    let (mut app, _) = app();
    let _ = app.update(Message::SelectAll);
    let first = run(app.update(Message::CopySelection)).await.messages;
    let _ = app.update(Message::CopiedInField);
    let again = run(app.update(Message::CopySelection)).await.messages;
    assert_eq!((first.len(), again.len()), (1, 1));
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
        columns: vec![column_meta("id", "INT")],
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
    let conn = add_connection(&mut app, DriverKind::MariaDb);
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
    assert_eq!(copied(&mut app, all).await, ["id\n1\n2"]);
    assert!(!is_busy(&app, tab));
    assert_eq!(app.toasts.last().unwrap().title, "Copied to clipboard");
}

#[tokio::test]
async fn a_copy_of_all_rows_that_comes_too_late_still_ends_its_run() {
    let (mut app, tab, in_transaction) = partly_loaded(MemoryExports::default()).await;
    let all = app.update(Message::CopyResult(tab));
    let newer = app.update(Message::Copy("newer".into(), "Cell".into()));
    assert_eq!(copied(&mut app, newer).await, ["newer"]);
    app.toasts.clear();
    assert!(is_busy(&app, tab));
    assert!(copied(&mut app, all).await.is_empty());
    dropped(&app, "2 rows");
    assert!(!is_busy(&app, tab), "the query is done all the same");

    let all = app.update(Message::CopyResult(tab));
    drop(app.update(Message::Copy("newer".into(), "Cell".into())));
    // Nothing runs again in a transaction.
    *in_transaction.lock().unwrap() = true;
    assert!(copied(&mut app, all).await.is_empty());
    assert_eq!(app.toasts.last().unwrap().title, "Copy failed");
    assert!(!is_busy(&app, tab));
    assert!(transaction_is_open(&app, tab), "what it left is known");
}

#[tokio::test]
async fn a_copy_of_all_rows_does_not_cancel_a_newer_one() {
    let (mut app, tab, _) = partly_loaded(MemoryExports::default()).await;
    let all = app.update(Message::CopyResult(tab));
    let _ = app.update(Message::SelectAll);
    let newer = app.update(Message::CopySelection);
    // All rows are there first: they are the newest until the other one is.
    assert_eq!(copied(&mut app, all).await, ["id\n1\n2"]);
    assert!(!is_busy(&app, tab));
    assert_eq!(copied(&mut app, newer).await, ["1\n2\n"]);
    assert_eq!(app.toasts.len(), 2);
}

#[tokio::test]
async fn a_copy_of_all_rows_wins_from_an_older_one() {
    let (mut app, tab, _) = partly_loaded(MemoryExports::default()).await;
    let _ = app.update(Message::SelectAll);
    let older = app.update(Message::CopySelection);
    let all = app.update(Message::CopyResult(tab));
    assert_eq!(copied(&mut app, all).await, ["id\n1\n2"]);
    app.toasts.clear();
    assert!(copied(&mut app, older).await.is_empty());
    dropped(&app, "2 rows × 1 column as TSV");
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
        options: csv(),
        path: Some(path.clone()),
        line_break: true,
        written: Arc::default(),
        stop: Arc::default(),
    };
    let export = app.update(Message::ExportTo {
        tab,
        job: Some(Box::new(job)),
    });
    assert!(copied(&mut app, export).await.is_empty());
    assert_eq!(saved.lock().unwrap()[&path], "id\n1\n2\n");
    assert_eq!(copied(&mut app, copy).await, ["1\n2\n"]);
}

const ALL: &str = "SELECT * FROM t";

/// An app of which the first 1,000 rows of each statement in `sql` are loaded.
fn first_rows(sql: &str) -> (App, u64) {
    let (mut app, _) = app();
    let conn = app.tabs[0].conn;
    let _ = app.update(Message::Do(Action::OpenSql {
        conn,
        database: None,
        sql: sql.into(),
    }));
    let tab = app.active_tab.unwrap();
    drop(crate::window::run_sql(&mut app, tab, true));
    let set = ResultSet {
        columns: vec![column_meta("id", "INT")],
        rows: (0..1000)
            .map(|n| vec![Cell::Text(n.to_string())])
            .collect::<Vec<_>>()
            .into(),
        truncated: true,
        ..ResultSet::default()
    };
    let _ = app.update(query_done(tab, sql, Ok(vec![set; sql.split(';').count()])));
    app.toasts.clear();
    (app, tab)
}

/// The query ran again and gave all its rows, for the copy with this number.
fn all_rows(tab: u64, copy: u64) -> Message {
    Message::Worker(Response::Exported {
        tab,
        sql: script(Dialect::MySql, ALL),
        copy: Some(copy),
        result: Ok(Exported {
            rows: 3000,
            path: None,
            text: "id\n1\n2".into(),
            chars: 6,
            speed: Default::default(),
        }),
        lost_session: false,
        in_transaction: None,
    })
}

#[tokio::test]
async fn a_late_copy_of_all_rows_does_not_replace_a_newer_one() {
    for newer in [
        Message::Copy("newer".into(), "Cell".into()),
        Message::CopiedInField,
    ] {
        let (mut app, tab) = first_rows(ALL);
        drop(app.update(Message::CopyResult(tab)));
        assert!(app.tab(tab).unwrap().kind.is_busy(), "it runs again");
        drop(app.update(newer));
        app.toasts.clear();
        let late = app.update(all_rows(tab, 1));
        assert!(copied(&mut app, late).await.is_empty());
        dropped(&app, "3,000 rows");
        assert!(!app.tab(tab).unwrap().kind.is_busy());
        // The next one is the newest again.
        drop(app.update(Message::CopyResult(tab)));
        let task = app.update(all_rows(tab, 3));
        assert_eq!(copied(&mut app, task).await.len(), 1);
    }
}

/// Cmd+C and Cmd+X in a field, as keys. Without a selection they copy nothing.
#[tokio::test]
async fn only_a_field_that_copies_something_drops_a_copy_of_all_rows() {
    let command = |key: &str| {
        let key = keyboard::Key::Character(key.into());
        Event::Keyboard(keyboard::Event::KeyPressed {
            key: key.clone(),
            modified_key: key,
            physical_key: Physical::Unidentified(NativeCode::Unidentified),
            location: keyboard::Location::Standard,
            modifiers: Modifiers::COMMAND,
            text: None,
            repeat: false,
        })
    };
    let holds = |keys| Event::Keyboard(keyboard::Event::ModifiersChanged(keys));
    for editor in [true, false] {
        for key in ["c", "x"] {
            for selected in [false, true] {
                let (mut app, tab) = first_rows(ALL);
                app.nav_filter = "customers".into();
                drop(app.update(Message::CopyResult(tab)));
                let mut window = Window::new(app, (1280.0, 800.0));
                window.app.toasts.clear();
                // In the SQL editor, or in the field above the navigator.
                window.click_at(match editor {
                    true => Point::new(900.0, 200.0),
                    false => window.bounds("customers").expect("the field").center(),
                });
                window.send(vec![holds(Modifiers::COMMAND)]);
                if selected {
                    window.send(vec![command("a")]);
                }
                window.send(vec![command(key)]);
                let what = format!("editor {editor}, {key}, selected {selected}");
                let in_field = if editor { ALL } else { "customers" };
                let expect = selected.then(|| in_field.to_string());
                assert_eq!(window.clipboard, expect, "{what}");

                let late = window.app.update(all_rows(tab, 1));
                let copied = copied(&mut window.app, late).await;
                if selected {
                    assert!(copied.is_empty(), "{what}");
                    dropped(&window.app, "3,000 rows");
                } else {
                    assert_eq!(copied, ["id\n1\n2"], "{what}");
                }
            }
        }
    }
}

/// The query did not give all its rows.
fn no_rows(tab: u64, copy: u64) -> Message {
    Message::Worker(Response::Exported {
        tab,
        sql: script(Dialect::MySql, ALL),
        copy: Some(copy),
        result: Err(DbError::Query("deadlock".into())),
        lost_session: false,
        in_transaction: None,
    })
}

#[tokio::test]
async fn a_newer_copy_that_fails_leaves_the_older_one() {
    let (mut app, tab) = first_rows(ALL);
    let older = app.update(Message::Copy("oldest".into(), "Cell".into()));
    assert_eq!(copied(&mut app, older).await, ["oldest"]);
    let _ = app.update(Message::SelectAll);
    let older = app.update(Message::CopySelection);
    drop(app.update(Message::CopyResult(tab)));
    drop(app.update(no_rows(tab, 3)));
    assert_eq!(app.toasts.last().unwrap().title, "Copy failed");
    assert_eq!(copied(&mut app, older).await.len(), 1, "it is the newest");
}

#[tokio::test]
async fn a_busy_tab_goes_on_with_what_it_does() {
    let (mut app, tab) = first_rows(ALL);
    drop(app.update(Message::CopyResult(tab)));
    for again in [Message::CopyResult(tab), Message::OpenExport(tab)] {
        app.toasts.clear();
        let task = app.update(again);
        assert!(copied(&mut app, task).await.is_empty());
        assert!(app.export_dialog.is_none());
        assert_eq!(app.toasts.len(), 1);
        assert_eq!(app.toasts[0].title, "The tab is busy");
        assert!(app.toasts[0].body.contains("export of its rows"));
    }
    // The first one is still the newest.
    let task = app.update(all_rows(tab, 1));
    assert_eq!(copied(&mut app, task).await, ["id\n1\n2"]);

    // It is loading more rows.
    let q = app.tabs.iter_mut().find(|t| t.id == tab).unwrap();
    let TabKind::Sql(sql) = &mut q.kind else {
        panic!("no SQL tab");
    };
    (sql.query.scroll.y, sql.query.scroll.height) = (900.0 * 24.0, 200.0);
    let _ = app.update(Message::Frame(Instant::now()));
    assert!(app.tab(tab).unwrap().kind.is_busy());
    app.toasts.clear();
    let task = app.update(Message::CopyResult(tab));
    assert!(copied(&mut app, task).await.is_empty());
    assert_eq!(app.toasts[0].title, "The tab is busy");
    assert!(app.toasts[0].body.contains("loading more rows"));
}

#[tokio::test]
async fn a_copy_of_all_rows_ends_the_same_however_many_are_loaded() {
    let (mut app, tab) = first_rows(ALL);
    drop(app.update(Message::CopyResult(tab)));
    let task = app.update(all_rows(tab, 1));
    assert_eq!(copied(&mut app, task).await, ["id\n1\n2"]);
    let said = &app.toasts.last().unwrap().body;
    assert!(said.starts_with("3,000 rows") && said.contains("· 6 characters"));

    // The worker leaves the line break out.
    let (mut app, tab, _) = partly_loaded(MemoryExports::default()).await;
    let task = app.update(Message::CopyResult(tab));
    assert_eq!(copied(&mut app, task).await, ["id\n1\n2"]);
    let said = &app.toasts.last().unwrap().body;
    assert!(said.starts_with("2 rows") && said.contains("· 6 characters"));

    // From the window it is the text of a file, as for loaded rows.
    let _ = app.update(Message::OpenExport(tab));
    let task = app.update(Message::Export(ExportMessage::Copy));
    assert_eq!(copied(&mut app, task).await, ["id\n1\n2\n"]);
}

/// Without a connection, and for a script, which runs only once.
#[tokio::test]
async fn what_can_not_run_again_is_copied_as_far_as_it_is_loaded() {
    for sql in [ALL, "SELECT * FROM t; SELECT * FROM u"] {
        let (mut app, tab) = first_rows(sql);
        if sql == ALL {
            let conn = app.tab(tab).unwrap().conn;
            let _ = app.update(Message::Do(Action::Disconnect(conn)));
            app.toasts.clear();
        }
        let task = app.update(Message::CopyResult(tab));
        let text = copied(&mut app, task).await.pop().expect("a copy");
        assert_eq!(text.lines().count(), 1001);
        assert!(text.ends_with("\n999"));
        assert_eq!(app.toasts.len(), 1);
        let said = &app.toasts[0].body;
        assert!(said.starts_with("Only the 1,000 loaded rows"), "{said}");
        let why = match sql {
            ALL => "There are more, but connect first.",
            _ => "There are more, but run this statement alone to get them.",
        };
        assert!(said.contains(why), "{said}");

        let _ = app.update(Message::OpenExport(tab));
        assert!(!app.export_dialog.as_ref().unwrap().whole);
        let window = crate::window::Window::new(app, (800.0, 500.0));
        let texts = window.texts();
        assert!(
            texts.iter().any(|t| t == "Loaded rows (1,000)"),
            "{texts:?}"
        );
        assert!(!texts.iter().any(|t| t.starts_with("All (")), "{texts:?}");
        let why = texts.iter().filter(|t| t.starts_with("There are more"));
        assert_eq!(why.count(), 1, "{texts:?}");
        let mut app = window.app;
        let preview = app.export_dialog.as_ref().unwrap().preview.text();
        assert!(preview.contains("… 990 more loaded rows"), "{preview}");
        let task = app.update(Message::Export(ExportMessage::Copy));
        let text = copied(&mut app, task).await.pop().expect("a copy");
        assert_eq!(text.lines().count(), 1001);
        let said = &app.toasts.last().unwrap().body;
        assert!(said.contains("There are more"), "{said}");
    }
}

#[tokio::test]
async fn all_that_is_loaded_is_not_said_to_be_a_part() {
    let (mut app, tab) = app();
    let task = app.update(Message::CopyResult(tab));
    copied(&mut app, task).await;
    assert!(app.toasts[0].body.starts_with("2 rows as TSV"));
    let _ = app.update(Message::OpenExport(tab));
    let window = crate::window::Window::new(app, (800.0, 500.0));
    assert!(window.shows("All (2 rows)"));
}
