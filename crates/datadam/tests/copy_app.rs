//! Copying rows: the text is written in the background, and must be the text
//! of the rows and the moment the user chose.

mod window;

use std::time::Instant;

use datadam::app::{Action, App, Message, TabKind};
use datadam::ui::export_dialog::{ExportMessage, Scope};
use datadam::worker::Response;
use datadam_core::domain::export::Format;
use datadam_core::domain::{Cell, ColumnMeta, ConnectionConfig, DriverKind, ResultSet};
use datadam_core::error::DbError;
use datadam_core::ports::Database;
use datadam_core::testing::FakeDatabase;
use datadam_core::usecase::export_all::Exported;
use iced::Task;
use iced::futures::StreamExt;
use iced_test::runtime::{Action as Effect, clipboard, task};

/// An app with an SQL tab that shows two rows.
fn app() -> (App, u64) {
    let mut app = App::new(datadam_core::testing::ports());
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
            rows: vec![vec![text("2"), Cell::Null], vec![text("1"), text("a\tb")]],
            ..ResultSet::default()
        }]),
        lost_session: false,
        in_transaction: None,
        session_database: None,
    }));
    app.toasts.clear();
    (app, tab)
}

/// Runs a task to its end: the messages it sends and what it puts on the
/// clipboard.
async fn run(task: Task<Message>) -> (Vec<Message>, Vec<String>) {
    let (mut messages, mut copied) = (Vec::new(), Vec::new());
    if let Some(mut effects) = task::into_stream(task) {
        while let Some(effect) = effects.next().await {
            match effect {
                Effect::Output(message) => messages.push(message),
                Effect::Clipboard(clipboard::Action::Write { contents, .. }) => {
                    copied.push(contents);
                }
                _ => {}
            }
        }
    }
    (messages, copied)
}

/// What is on the clipboard after `task`.
async fn copied(app: &mut App, task: Task<Message>) -> Vec<String> {
    let (messages, mut copied) = run(task).await;
    for message in messages {
        copied.extend(run(app.update(message)).await.1);
    }
    copied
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
    dropped(&app, "2 row(s) as TSV, with header");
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
async fn a_copy_has_the_rows_from_when_it_was_asked_for() {
    let (mut app, tab) = app();
    let task = app.update(Message::CopyResult(tab));
    let _ = app.update(Message::SortColumn(tab, 0));
    let shown = app.update(Message::OpenExport(tab));
    drop(shown);
    let preview = app.export_dialog.as_ref().unwrap().preview.text();
    assert!(preview.starts_with("id,name\n1,"), "sorted: {preview}");
    assert_eq!(copied(&mut app, task).await, ["id\tname\n2\tNULL\n1\ta b"]);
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
    let _ = app.update(Message::Run { tab, script: true });
    let set = ResultSet {
        columns: vec![ColumnMeta {
            name: "id".into(),
            type_name: "INT".into(),
            origin: None,
        }],
        rows: (0..1000).map(|n| vec![Cell::Text(n.to_string())]).collect(),
        truncated: true,
        ..ResultSet::default()
    };
    let _ = app.update(Message::Worker(Response::QueryDone {
        tab,
        sql: sql.into(),
        result: Ok(vec![set; sql.split(';').count()]),
        lost_session: false,
        in_transaction: None,
        session_database: None,
    }));
    app.toasts.clear();
    (app, tab)
}

/// The query ran again and gave all its rows.
fn all_rows(tab: u64) -> Message {
    Message::Worker(Response::Exported {
        tab,
        sql: ALL.into(),
        result: Ok(Exported {
            rows: 3000,
            path: None,
            text: "id\n1\n2\n".into(),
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
        let late = app.update(all_rows(tab));
        assert!(copied(&mut app, late).await.is_empty());
        dropped(&app, "3,000 row(s)");
        assert!(!app.tab(tab).unwrap().kind.is_busy());
        // The next one is the newest again.
        drop(app.update(Message::CopyResult(tab)));
        let task = app.update(all_rows(tab));
        assert_eq!(copied(&mut app, task).await.len(), 1);
    }
}

/// The query did not give all its rows.
fn no_rows(tab: u64) -> Message {
    Message::Worker(Response::Exported {
        tab,
        sql: ALL.into(),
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
    drop(app.update(no_rows(tab)));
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
    let task = app.update(all_rows(tab));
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
    let task = app.update(all_rows(tab));
    assert_eq!(copied(&mut app, task).await, ["id\n1\n2"]);
    let said = &app.toasts.last().unwrap().body;
    assert!(said.starts_with("3,000 row(s)") && said.contains("· 6 characters"));

    // From the window it is the text of a file, as for loaded rows.
    let _ = app.update(Message::OpenExport(tab));
    drop(app.update(Message::Export(ExportMessage::Copy)));
    let task = app.update(all_rows(tab));
    assert_eq!(copied(&mut app, task).await, ["id\n1\n2\n"]);
}

/// Without a connection, and for a script, which runs only once.
#[tokio::test]
async fn what_can_not_run_again_is_copied_as_far_as_it_is_loaded() {
    for sql in [ALL, "SELECT * FROM t; SELECT * FROM u"] {
        let (mut app, tab) = first_rows(sql);
        if sql == ALL {
            let conn = app.tab(tab).unwrap().conn;
            let _ = app.update(Message::Worker(Response::Disconnected(conn)));
            app.toasts.clear();
        }
        let task = app.update(Message::CopyResult(tab));
        let text = copied(&mut app, task).await.pop().expect("a copy");
        assert_eq!(text.lines().count(), 1001);
        assert!(text.ends_with("\n999"));
        assert_eq!(app.toasts.len(), 1);
        let said = &app.toasts[0].body;
        assert!(said.starts_with("Only the 1,000 loaded row(s)"), "{said}");
        let why = match sql {
            ALL => "There are more, but connect first.",
            _ => "There are more, but run this statement alone to get them.",
        };
        assert!(said.contains(why), "{said}");

        let _ = app.update(Message::OpenExport(tab));
        assert!(!app.export_dialog.as_ref().unwrap().whole);
        let window = window::Window::new(app, (800.0, 500.0));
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
    assert!(app.toasts[0].body.starts_with("2 row(s) as TSV"));
    let _ = app.update(Message::OpenExport(tab));
    let window = window::Window::new(app, (800.0, 500.0));
    assert!(window.shows("All (2 rows)"));
}
