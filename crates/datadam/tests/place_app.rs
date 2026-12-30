//! Which connection, database and server a tab or a window is on, as it is on
//! the screen.

mod window;

use std::sync::Arc;
use std::time::Instant;

use datadam::app::{Action, App, Message, PendingRun};
use datadam::ui::connection_dialog::DialogMessage;
use datadam::ui::row_editor::RowEditorMessage;
use datadam::worker::Response;
use datadam_core::domain::ConnectionMode::{self, Cautious, Normal, ReadOnly};
use datadam_core::domain::DriverKind::{self, MariaDb, MySql, Postgres};
use datadam_core::domain::{
    Cell, ColumnInfo, ColumnMeta, ConnId, ConnectionConfig, IndexInfo, ResultSet, TableStructure,
};
use datadam_core::error::DbError;
use datadam_core::ports::Ports;
use datadam_core::testing::{FakeConnector, FakeDatabase};
use iced::{Event, Rectangle, Size, Theme, mouse};
use window::Window;

const SIZE: (f32, f32) = (1280.0, 800.0);
const SMALLEST: (f32, f32) = (800.0, 500.0);
const MODES: [ConnectionMode; 3] = [Normal, Cautious, ReadOnly];

fn app() -> App {
    let mut app = App::new(datadam_core::testing::ports());
    app.motion.enabled = false;
    app
}

fn config(driver: DriverKind, name: &str, mode: ConnectionMode) -> ConnectionConfig {
    let mut config = ConnectionConfig::new(driver);
    config.name = name.into();
    config.password = "secret".into();
    config.host = "db.example.com".into();
    config.mode = mode;
    if driver == Postgres {
        config.database = Some("shop".into());
    }
    config
}

fn add(app: &mut App, config: ConnectionConfig) -> ConnId {
    let id = config.id;
    app.config.upsert(config);
    id
}

fn with(driver: DriverKind, name: &str, mode: ConnectionMode) -> (App, ConnId) {
    let mut app = app();
    let id = add(&mut app, config(driver, name, mode));
    (app, id)
}

fn open(app: &mut App, action: Action) -> u64 {
    let _ = app.update(Message::Do(action));
    app.active_tab.expect("a tab")
}

fn open_sql(app: &mut App, conn: ConnId, database: Option<&str>, sql: &str) -> u64 {
    let (database, sql) = (database.map(str::to_string), sql.to_string());
    open(
        app,
        Action::OpenSql {
            conn,
            database,
            sql,
        },
    )
}

fn answer(app: &mut App, tab: u64, result: Result<Vec<ResultSet>, String>) {
    let _ = app.update(Message::Worker(Response::QueryDone {
        tab,
        sql: "SELECT 1".into(),
        result,
        lost_session: false,
        in_transaction: None,
        session_database: None,
    }));
}

/// A tab with the row `id = 12` of a table with this many columns.
fn open_rows(app: &mut App, conn: ConnId, database: &str, table: &str, columns: usize) -> u64 {
    let (database, table) = (database.to_string(), table.to_string());
    let tab = open(
        app,
        Action::OpenData {
            conn,
            database,
            table,
        },
    );
    let name = |i| match i {
        0 => "id".to_string(),
        i => format!("column_{i}"),
    };
    let info = |i| ColumnInfo {
        name: name(i),
        column_type: "int".into(),
        nullable: false,
        key: if i == 0 { "PRI".into() } else { String::new() },
        default: None,
        extra: String::new(),
        comment: String::new(),
    };
    let meta = |i| ColumnMeta {
        name: name(i),
        type_name: "INT".into(),
        origin: None,
    };
    let structure = TableStructure {
        columns: (0..columns).map(info).collect(),
        indexes: vec![IndexInfo {
            name: "PRIMARY".into(),
            unique: true,
            primary: true,
            columns: vec!["id".into()],
            index_type: "BTREE".into(),
        }],
        ddl: String::new(),
    };
    let _ = app.update(Message::Worker(Response::Structure(tab, Ok(structure))));
    let rows = ResultSet {
        columns: (0..columns).map(meta).collect(),
        rows: vec![vec![Cell::Text("12".into()); columns]],
        ..ResultSet::default()
    };
    answer(app, tab, Ok(vec![rows]));
    assert_eq!(
        app.rows_editable(tab).is_ok(),
        app.mode(conn) != ReadOnly,
        "{:?}",
        app.rows_editable(tab)
    );
    tab
}

fn open_structure(app: &mut App, conn: ConnId, database: &str, table: &str) -> u64 {
    let (database, table) = (database.to_string(), table.to_string());
    let action = Action::OpenStructure {
        conn,
        database,
        table,
    };
    open(app, action)
}

/// The texts on the screen, in order, and the app again.
fn texts(app: App, size: (f32, f32)) -> (App, Vec<String>) {
    let window = Window::new(app, size);
    let texts = window.texts();
    (window.app, texts)
}

/// Whether these texts are on the screen directly after each other.
fn has(texts: &[String], wanted: &[&str]) -> bool {
    texts.windows(wanted.len()).any(|part| part == wanted)
}

/// What is drawn in the window on top, which starts with this title.
fn below<'a>(texts: &'a [String], title: &str) -> &'a [String] {
    // Not a button with the same text, which has another one after it.
    let button = |i: usize| ["Cancel", "Back"].contains(&texts[i + 1].as_str());
    let start = (0..texts.len() - 1)
        .rev()
        .find(|i| texts[*i].starts_with(title) && !button(*i));
    &texts[start.unwrap_or_else(|| panic!("no {title} in {texts:?}"))..]
}

fn mode_text(mode: ConnectionMode) -> Option<&'static str> {
    match mode {
        Normal => None,
        Cautious => Some("⚠ Cautious"),
        ReadOnly => Some("🔒 Read only"),
    }
}

#[test]
fn every_kind_of_tab_has_the_bar() {
    for mode in MODES {
        for driver in DriverKind::ALL {
            let (mut app, conn) = with(driver, "Bob-db", mode);
            let (icon, server, schema, table, chosen) = match driver {
                MySql => ("My", "3306", "shop", "› shop › klant", "› shop"),
                MariaDb => ("Ma", "3306", "shop", "› shop › klant", "› shop"),
                Postgres => (
                    "Pg",
                    "5432",
                    "public",
                    "› shop › public › klant",
                    "› shop › public",
                ),
            };
            let server = format!("db.example.com:{server}");
            for (kind, path) in [
                ("data", table),
                ("relations", table),
                ("structure", table),
                ("sql", chosen),
            ] {
                match kind {
                    "data" => open_rows(&mut app, conn, schema, "klant", 2),
                    "relations" => {
                        let data = app.active_tab.unwrap();
                        let tab = open(&mut app, Action::ShowRelations(data, 0));
                        assert_ne!(tab, data);
                        tab
                    }
                    "structure" => open_structure(&mut app, conn, schema, "klant"),
                    _ => open_sql(&mut app, conn, Some(schema), ""),
                };
                let shown;
                (app, shown) = texts(app, SIZE);
                let mut bar = vec![icon, "Bob-db", path, &server];
                bar.extend(mode_text(mode));
                assert!(has(&shown, &bar), "{kind}: {bar:?} in {shown:?}");
                // The mode is there once, and no other.
                for text in MODES.into_iter().filter_map(mode_text) {
                    let count = shown.iter().filter(|t| *t == text).count();
                    let wanted = usize::from(mode_text(mode) == Some(text));
                    assert_eq!(count, wanted, "{kind}: {text}");
                }
            }
        }
    }
}

#[test]
fn postgres_without_a_database_shows_that_of_the_user() {
    let mut app = app();
    let mut connection = config(Postgres, "Bob-db", Normal);
    connection.database = None;
    connection.user = "bob".into();
    let conn = add(&mut app, connection);
    open_sql(&mut app, conn, None, "");
    let (_, shown) = texts(app, SIZE);
    assert!(has(&shown, &["Pg", "Bob-db", "› bob"]), "{shown:?}");
}

#[test]
fn a_tab_has_the_icon_the_title_the_name_and_the_mark() {
    for (mode, mark) in [
        (Normal, None),
        (Cautious, Some("⚠")),
        (ReadOnly, Some("🔒")),
    ] {
        let (mut app, conn) = with(Postgres, "Bob-db", mode);
        open_rows(&mut app, conn, "public", "klant", 2);
        let (_, shown) = texts(app, SIZE);
        let mut tab = vec!["Pg", "public.klant", "· Bob-db"];
        tab.extend(mark);
        tab.push("✕");
        assert!(has(&shown, &tab), "{tab:?} in {shown:?}");
    }
}

#[test]
fn the_same_table_on_two_connections_differs() {
    let (mut app, test) = with(Postgres, "Test", Normal);
    let production = add(&mut app, config(Postgres, "Production", Normal));
    for conn in [test, production] {
        open_rows(&mut app, conn, "public", "klant", 2);
    }
    let (_, shown) = texts(app, SIZE);
    for name in ["· Test", "· Production"] {
        assert!(has(&shown, &["public.klant", name]), "{shown:?}");
    }
    // The bar is that of the tab in front.
    let bar = ["Production", "› shop › public › klant"];
    assert!(has(&shown, &bar), "{shown:?}");
    assert!(!has(&shown, &["Test", "› shop › public › klant"]));
}

#[test]
fn an_sql_tab_has_the_name_once() {
    let (mut app, conn) = with(MySql, "Bob-db", Normal);
    open_sql(&mut app, conn, Some("shop"), "");
    let (_, shown) = texts(app, SIZE);
    assert!(has(&shown, &["My", "SQL", "· Bob-db", "✕"]), "{shown:?}");
    assert!(!shown.iter().any(|t| t.contains("SQL: ")), "{shown:?}");
}

#[test]
fn a_chosen_database_is_in_the_bar_at_once() {
    let (mut app, conn) = with(MySql, "Bob-db", Normal);
    let tab = open_sql(&mut app, conn, Some("shop"), "");
    let choice = datadam::app::DbChoice(Some("archive".into()));
    let _ = app.update(Message::SetDatabase(tab, choice));
    let (_, shown) = texts(app, SIZE);
    assert!(has(&shown, &["Bob-db", "› archive"]), "{shown:?}");
}

fn delete_row(app: &mut App, tab: u64) {
    let _ = app.update(Message::Do(Action::DeleteRow(tab, 0)));
    assert!(app.confirm_delete.is_some());
}

fn run(app: &mut App, tab: u64) {
    let _ = app.update(Message::Run { tab, script: true });
    assert!(app.confirm_run.is_some());
}

/// Two connections that differ in nothing but the PostgreSQL database.
#[test]
fn two_databases_on_one_server_differ() {
    for name in ["Bob-db", ""] {
        let shown = ["shop", "archive"].map(|database| {
            let mut app = app();
            let mut connection = config(Postgres, name, Normal);
            connection.database = Some(database.into());
            let conn = add(&mut app, connection);
            let tab = open_rows(&mut app, conn, "public", "klant", 2);
            let bar;
            (app, bar) = texts(app, SIZE);
            let path = format!("› {database} › public › klant");
            assert!(bar.contains(&path), "{bar:?}");

            delete_row(&mut app, tab);
            let delete;
            (app, delete) = texts(app, SIZE);
            let delete = below(&delete, "Delete row?").to_vec();
            let _ = app.update(Message::CancelDelete);

            let _ = app.update(Message::Do(Action::AddRow(tab)));
            let edit;
            (app, edit) = texts(app, SIZE);
            let edit = below(&edit, "Add row").to_vec();
            app.row_editor = None;

            let tab = open_sql(&mut app, conn, None, "DELETE FROM t");
            run(&mut app, tab);
            let run = texts(app, SIZE).1;
            let run = below(&run, "Change every row?").to_vec();
            [delete, edit, run]
        });
        for (shop, archive) in shown[0].iter().zip(&shown[1]) {
            let has = |texts: &[String], name: &str| texts.iter().any(|t| t.contains(name));
            assert!(has(shop, "shop") && !has(shop, "archive"), "{shop:?}");
            assert!(has(archive, "archive"), "{archive:?}");
        }
    }
}

#[test]
fn without_a_name_the_server_is_not_repeated() {
    let (mut app, conn) = with(MySql, "", Normal);
    let tab = open_rows(&mut app, conn, "shop", "klant", 2);
    delete_row(&mut app, tab);
    let (_, shown) = texts(app, SIZE);
    let name = "root@db.example.com:3306";
    assert!(has(&shown, &["My", name, "› shop › klant"]), "{shown:?}");
    assert!(!shown.iter().any(|t| t == "db.example.com:3306"));
    let question = below(&shown, "Delete row?").join(" ");
    assert_eq!(question.matches("db.example.com").count(), 1, "{question}");
}

/// Also with its tabs and a window open.
#[tokio::test]
async fn a_changed_connection_shows_at_once() {
    let (mut app, conn) = with(MySql, "Bob-db", Normal);
    open_rows(&mut app, conn, "shop", "klant", 2);
    open_sql(&mut app, conn, None, "");
    let _ = app.update(Message::Do(Action::EditConnection(conn)));
    for change in [
        DialogMessage::Name("Production".into()),
        DialogMessage::Mode(Cautious),
        DialogMessage::Save,
    ] {
        let _ = app.update(Message::Dialog(change));
    }
    assert!(app.dialog.is_none());
    let (_, shown) = texts(app, SIZE);
    let server = "db.example.com:3306";
    assert!(
        has(
            &shown,
            &["My", "Production", "› no database", server, "⚠ Cautious"]
        ),
        "{shown:?}"
    );
    assert!(has(&shown, &["shop.klant", "· Production", "⚠"]));
    assert!(has(&shown, &["SQL", "· Production", "⚠"]));
    let tabs = shown.iter().filter(|t| t.contains("Bob-db")).count();
    let logged = shown.iter().filter(|t| t.contains("Connection")).count();
    assert!(tabs <= logged, "{shown:?}");
}

/// Opens a transaction in a new SQL tab.
fn transaction(app: &mut App, conn: ConnId) -> u64 {
    let sql = "UPDATE t SET a = 1 WHERE id = 1";
    let tab = open_sql(app, conn, None, sql);
    let _ = app.update(Message::Run { tab, script: true });
    if app.confirm_run.is_some() {
        let _ = app.update(Message::ConfirmRun);
    }
    let _ = app.update(Message::Worker(Response::QueryDone {
        tab,
        sql: sql.into(),
        result: Ok(vec![]),
        lost_session: false,
        in_transaction: Some(true),
        session_database: None,
    }));
    tab
}

#[test]
fn log_messages_and_questions_name_the_connection() {
    let (mut app, test) = with(MySql, "Test", Normal);
    let production = add(&mut app, config(Postgres, "Production", Cautious));
    let tab = transaction(&mut app, test);
    transaction(&mut app, production);
    let toast = |app: &App, title: &str| app.toasts.iter().any(|t| t.title == title);
    assert!(toast(&app, "Done: SQL · Test"));
    assert!(toast(&app, "Done: SQL · Production"));

    // Quitting rolls back those of both.
    let _ = app.update(Message::CloseRequested);
    let shown;
    (app, shown) = texts(app, SIZE);
    let question = below(&shown, "Quit Datadam?");
    for line in ["SQL · Test · 1 statement", "SQL · Production · 1 statement"] {
        assert!(question.iter().any(|t| t == line), "{question:?}");
    }
    let _ = app.update(Message::CancelDiscard);

    // The present name counts, not the one the tab was opened with.
    let mut renamed = app.config.get(test).unwrap().clone();
    renamed.name = "Staging".into();
    app.config.upsert(renamed);
    let ended = |commit, result| Response::TransactionEnded {
        tab,
        commit,
        result,
        in_transaction: Some(true),
        lost_session: false,
    };
    let _ = app.update(Message::EndTransaction { tab, commit: true });
    let _ = app.update(Message::Worker(ended(true, Err("deadlock".into()))));
    let line = "[SQL · Staging] Commit failed: deadlock";
    assert!(app.log.iter().any(|l| l.contains(line)), "{:?}", app.log);
    let _ = app.update(Message::EndTransaction { tab, commit: false });
    let _ = app.update(Message::Worker(ended(false, Ok(()))));
    let last = app.toasts.last().unwrap();
    assert_eq!(
        (last.title.as_str(), last.body.as_str()),
        ("Rolled back", "SQL · Staging")
    );

    let rows = open_rows(&mut app, production, "public", "klant", 2);
    answer(&mut app, rows, Err("no such table".into()));
    let line = "[public.klant · Production] Error: no such table";
    assert!(app.log.iter().any(|l| l.contains(line)), "{:?}", app.log);
    let structure = open_structure(&mut app, production, "public", "klant");
    let failed = Response::Structure(structure, Err("gone".into()));
    let _ = app.update(Message::Worker(failed));
    assert!(toast(&app, "Loading ⚙ public.klant · Production failed"));
}

#[test]
fn every_window_names_the_connection() {
    for mode in [Normal, Cautious] {
        for (driver, server) in [
            (MySql, "db.example.com:3306"),
            (Postgres, "shop on db.example.com:5432"),
        ] {
            let schema = if driver == Postgres { "public" } else { "shop" };
            let table = format!("{schema}.klant");
            let check = |app: App, title: &str| {
                let (app, shown) = texts(app, SIZE);
                let window = below(&shown, title);
                assert!(window.iter().any(|t| t == "Bob-db"), "{window:?}");
                let all = window.join(" ");
                assert_eq!(all.matches("Bob-db").count(), 1, "{mode:?}: {all}");
                assert_eq!(all.matches(server).count(), 1, "{mode:?}: {all}");
                (app, all)
            };
            let (mut app, conn) = with(driver, "Bob-db", mode);
            let tab = open_rows(&mut app, conn, schema, "klant", 2);

            let mut all;
            for (action, title) in [
                (Action::AddRow(tab), "Add row"),
                (Action::DuplicateRow(tab, 0), "Duplicate row"),
                (Action::EditRow(tab, 0), "Edit row"),
            ] {
                let _ = app.update(Message::Do(action));
                let row = Ok(vec![Cell::Text("12".into()); 2]);
                let _ = app.update(Message::Worker(Response::RowFetched(tab, row)));
                (app, all) = check(app, title);
                assert!(all.contains(&table), "{all}");
                let value = RowEditorMessage::Line(1, "13".into());
                let _ = app.update(Message::RowEditor(value));
                if mode == Cautious {
                    // The question before saving is in the same window.
                    let _ = app.update(Message::RowEditor(RowEditorMessage::Save));
                    (app, all) = check(app, title);
                    assert!(all.contains("⚠ You are about to change data."), "{all}");
                }
                app.row_editor = None;
            }

            delete_row(&mut app, tab);
            (app, all) = check(app, "Delete row?");
            let sentence =
                format!("Row id = 12 will be deleted from {table} on Bob-db ({server}).");
            assert!(all.contains(&sentence), "{all}");
            assert_eq!(all.contains("⚠ This changes data."), mode == Cautious);
            let _ = app.update(Message::CancelDelete);

            for (sql, title, asks) in [
                ("DELETE FROM t", "Change every row?", true),
                (
                    "DELETE FROM t WHERE id = 1",
                    "Change data?",
                    mode == Cautious,
                ),
            ] {
                if asks {
                    let tab = open_sql(&mut app, conn, None, sql);
                    run(&mut app, tab);
                    (app, all) = check(app, title);
                    let note = all.contains("⚠ You are about to change data.");
                    assert_eq!(note, mode == Cautious, "{all}");
                    let _ = app.update(Message::CancelRun);
                }
            }
        }
    }
}

/// It says why the buttons are gone, so it has to be readable.
#[test]
fn the_reason_why_old_rows_cannot_be_changed_is_in_view() {
    for size in [SIZE, SMALLEST] {
        for name in ["Bob-db".to_string()].into_iter().chain(long_names()) {
            let (mut app, conn) = with(MySql, &name, Normal);
            let tab = open_rows(&mut app, conn, "shop", "klant", 2);
            let _ = app.update(Message::Do(Action::EditConnection(conn)));
            for change in [
                DialogMessage::Host("production.example.com".into()),
                DialogMessage::Save,
            ] {
                let _ = app.update(Message::Dialog(change));
            }
            assert!(app.rows_editable(tab).is_err());
            // Without the message that it was saved.
            app.toasts.clear();
            let mut window = Window::new(app, size);
            let texts = window.texts();
            let start = "Loaded before the settings of ";
            let reason = texts.iter().find(|t| t.starts_with(start));
            let reason = reason.expect("the reason").clone();
            assert!(reason.ends_with(" changed; refresh first"), "{reason}");
            inside(&mut window, &reason, Rectangle::with_size(Size::from(size)));
            let seen = window.visible(&reason).unwrap();
            let needed = width_of(&reason);
            assert!(seen.width >= needed - 1.0, "{size:?}: {seen:?}, {needed}");
            // In the smallest window the filters leave no room for the button;
            // Enter in one of them refreshes too.
            if size == SIZE {
                inside(&mut window, "⟳ Refresh", Rectangle::with_size(size.into()));
            }
        }
    }
}

/// How wide a small text is when it has all the room.
fn width_of(content: &str) -> f32 {
    use iced::advanced::text::Paragraph as _;
    use iced::advanced::{graphics::text::Paragraph, text};
    let paragraph = Paragraph::with_text(text::Text {
        content,
        bounds: Size::INFINITE,
        size: datadam::ui::style::size::SMALL.into(),
        line_height: text::LineHeight::default(),
        font: datadam::ui::style::SANS,
        align_x: text::Alignment::Default,
        align_y: iced::alignment::Vertical::Top,
        shaping: text::Shaping::Advanced,
        wrapping: text::Wrapping::None,
    });
    paragraph.min_width()
}

/// Names of one very long word and of many words.
fn long_names() -> [String; 2] {
    ["x".repeat(400), "production of the shop ".repeat(20)]
}

/// The last one with this text is whole and in this part of the window.
fn inside(window: &mut Window, label: &str, part: Rectangle) {
    let seen = window
        .visible_all(label)
        .pop()
        .unwrap_or_else(|| panic!("{label} is out of sight"));
    assert!(seen.height > 14.0, "{label} is cut: {seen:?}");
    let far = seen.position() + iced::Vector::new(seen.width, seen.height);
    assert!(
        part.contains(seen.position()) && part.contains(far),
        "{label}: {seen:?} in {part:?}"
    );
}

#[test]
fn long_names_keep_the_connection_and_the_buttons() {
    let all = Rectangle::with_size(Size::from(SMALLEST));
    for name in long_names() {
        for driver in [MySql, Postgres] {
            let mut app = app();
            let mut connection = config(driver, &name, Cautious);
            connection.host = format!("{}.example.com", "h".repeat(200));
            if driver == Postgres {
                connection.database = Some("d".repeat(63));
            }
            let conn = add(&mut app, connection);
            let table = "t".repeat(64);
            let tab = open_rows(&mut app, conn, &"s".repeat(64), &table, 6);

            let start: String = name.chars().take(4).collect();
            let mut window = Window::new(app, SMALLEST);
            let shown = window.texts();
            // In the bar: the name, cut, and the mode in full.
            let mode = shown
                .iter()
                .position(|t| t == "⚠ Cautious")
                .expect("the mode");
            let icon = shown[..mode]
                .iter()
                .rposition(|t| t == "My" || t == "Pg")
                .unwrap();
            let bar = &shown[icon + 1..mode];
            assert_eq!(bar.len(), 3, "{bar:?}");
            assert!(bar[0].starts_with(&start) && bar[0].ends_with('…'));
            assert!(bar[1].starts_with("› ") && bar[1].ends_with('…'));
            for text in ["⚠ Cautious", &bar[0].clone()] {
                inside(&mut window, text, all);
            }
            let mode = window.bounds("⚠ Cautious").unwrap();
            assert!(mode.height < 24.0, "{mode:?}");
            // And in the tab, with room for another one.
            let close = window.visible("✕").expect("the button to close the tab");
            let title = shown.iter().position(|t| t.starts_with("sss")).unwrap();
            assert!(shown[title + 1].starts_with(&format!("· {start}")));
            assert!(shown[title + 1].ends_with('…') && shown[title].ends_with('…'));
            let left = window.bounds(&shown[title]).unwrap().x;
            assert!(close.x + close.width - left < 400.0);

            let mut app = window.app;
            delete_row(&mut app, tab);
            let mut window = Window::new(app, SMALLEST);
            let shown = window.texts();
            let question = below(&shown, "Delete row?");
            assert!(question.iter().any(|t| t.starts_with(&start)));
            inside(&mut window, "Delete row?", all);
            inside(&mut window, "Delete", all);
            inside(&mut window, "Cancel", all);
            let mut app = window.app;
            let _ = app.update(Message::CancelDelete);

            for columns in [1, 4, 8, 20] {
                let mut app = self::app();
                let conn = add(&mut app, config(driver, &name, Cautious));
                let tab = open_rows(&mut app, conn, &"s".repeat(64), &table, columns);
                let _ = app.update(Message::Do(Action::AddRow(tab)));
                let value = RowEditorMessage::Line(0, "13".into());
                let _ = app.update(Message::RowEditor(value));
                let mut window = Window::new(app, SMALLEST);
                inside(&mut window, "Cancel", all);
                let save = Message::RowEditor(RowEditorMessage::Save);
                let _ = window.app.update(save);
                for button in ["Add row anyway", "Back"] {
                    inside(&mut window, button, all);
                }
                let shown = window.texts();
                let editor = below(&shown, "s");
                assert!(editor.iter().any(|t| t.starts_with(&start)), "{editor:?}");
            }

            let statements = |n| vec![format!("DELETE FROM {table}, {table}"); n];
            app.confirm_run = Some(PendingRun {
                tab,
                conn,
                database: None,
                sql: "DELETE FROM t".into(),
                max_rows: 10,
                writes: statements(9),
                unbounded: statements(7),
                asked: Instant::now(),
            });
            let mut window = Window::new(app, SMALLEST);
            for text in ["Change every row?", "Run anyway", "Cancel"] {
                inside(&mut window, text, all);
            }
            let shown = window.texts();
            let question = below(&shown, "Change every row?");
            assert!(question[1..3].iter().any(|t| t.starts_with(&start)));
        }
    }
}

/// First the path gives way, then the server, and the name last.
#[test]
fn the_name_is_the_last_to_be_shortened() {
    let name = "The shop of Bob in production";
    let table = "a_rather_long_name_for_a_table_with_the_customers_of_the_shop";
    let mut steps = vec![];
    for width in (460..1400).rev().step_by(40) {
        let (mut app, conn) = with(Postgres, name, ReadOnly);
        open_rows(&mut app, conn, "public", table, 2);
        let (_, shown) = texts(app, (width as f32, 600.0));
        let mode = shown.iter().position(|t| t == "🔒 Read only").unwrap();
        let icon = shown[..mode].iter().rposition(|t| t == "Pg").unwrap();
        let cut: Vec<bool> = shown[icon + 1..mode]
            .iter()
            .map(|t| t.ends_with('…'))
            .collect();
        if steps.last() != Some(&cut) {
            steps.push(cut);
        }
    }
    let order = [
        vec![false, false, false],
        vec![false, true, false],
        vec![false, true, true],
        vec![true, true, true],
    ];
    assert_eq!(steps[..], order[..steps.len()]);
    assert!(steps.len() >= 3, "{steps:?}");
}

/// Whether something lies over what is below this text while the mouse is on
/// it.
fn has_tooltip(window: &mut Window, label: &str) -> bool {
    let bounds = window.bounds(label).unwrap_or_else(|| panic!("no {label}"));
    let top = bounds.y + bounds.height + 12.0;
    let below = Rectangle::new(
        iced::Point::new(0.0, top),
        Size::new(window.size.width, window.size.height - top),
    );
    window.hover(label);
    let with_mouse = window.pixels(&Theme::Light, 1.0).part(below);
    window.cursor = mouse::Cursor::Unavailable;
    window.send(vec![Event::Mouse(mouse::Event::CursorLeft)]);
    window.pixels(&Theme::Light, 1.0).part(below) != with_mouse
}

#[test]
fn a_shortened_text_has_a_tooltip() {
    let long = "Production ".repeat(20);
    for (name, shortened) in [("Bob-db", false), (long.trim(), true)] {
        let (mut app, conn) = with(MySql, name, Cautious);
        open_rows(&mut app, conn, "shop", "klant", 2);
        let mut window = Window::new(app, SIZE);
        assert_eq!(has_tooltip(&mut window, "⚠ Cautious"), shortened);
        // A tab never has room for the server.
        assert!(has_tooltip(&mut window, "shop.klant"));
        // Not over an open menu: it would stay there.
        let menu = Message::ShowMenuAt(datadam::app::Menu::Help, iced::Point::new(600.0, 200.0));
        let _ = window.app.update(menu);
        assert!(!has_tooltip(&mut window, "⚠ Cautious"));
        assert!(!has_tooltip(&mut window, "shop.klant"));
        let _ = window.app.update(Message::CloseMenu);
        assert!(has_tooltip(&mut window, "shop.klant"));
        // And not over a question.
        window.app.confirm_discard = Some(datadam::app::PendingDiscard::Quit);
        assert!(!has_tooltip(&mut window, "shop.klant"));
    }
}

#[test]
fn the_badges_in_the_toolbars_are_gone() {
    for mode in [Cautious, ReadOnly] {
        let (mut app, conn) = with(MySql, "Bob-db", mode);
        open_sql(&mut app, conn, None, "");
        for _ in 0..2 {
            let shown;
            (app, shown) = texts(app, SIZE);
            for badge in ["⚠ cautious", "🔒 read only"] {
                assert!(!shown.iter().any(|t| t == badge), "{badge}");
            }
            open_rows(&mut app, conn, "shop", "klant", 2);
        }
    }
}

/// The most contrast in a part of the window with what is behind it.
fn contrast(window: &mut Window, theme: &Theme, label: &str, skip: f32) -> f32 {
    let mut bounds = window.bounds(label).unwrap_or_else(|| panic!("no {label}"));
    bounds.x += skip;
    bounds.width -= skip;
    let mut pixels = window.pixels(theme, 3.0).part(bounds);
    pixels.sort_unstable();
    let behind = pixels
        .chunk_by(|a, b| a == b)
        .max_by_key(|same| same.len())
        .unwrap()[0];
    let color = |[r, g, b]: [u8; 3]| iced::Color::from_rgb8(r, g, b);
    pixels
        .iter()
        .map(|pixel| color(*pixel).relative_contrast(color(behind)))
        .fold(0.0, f32::max)
}

#[test]
fn the_bar_and_the_tabs_are_readable() {
    for mode in MODES {
        let (mut app, conn) = with(MySql, "Bob-db", mode);
        open_sql(&mut app, conn, None, "");
        open_rows(&mut app, conn, "shop", "klant", 2);
        let mut window = Window::new(app, SIZE);
        for theme in [Theme::Light, Theme::Dark] {
            let mut texts = vec![
                ("› shop › klant", 0.0),
                ("db.example.com:3306", 0.0),
                // The first is in the tab behind the other one.
                ("· Bob-db", 0.0),
            ];
            // Not the mark in front of it, which can be a picture.
            texts.extend(mode_text(mode).map(|text| (text, 24.0)));
            for (text, skip) in texts {
                let contrast = contrast(&mut window, &theme, text, skip);
                assert!(contrast >= 4.5, "{text}, {mode:?}, {theme}: {contrast}");
            }
        }
        // And in the tab in front.
        let tab = window.app.tabs[0].id;
        let _ = window.app.update(Message::Do(Action::CloseTab(tab)));
        for theme in [Theme::Light, Theme::Dark] {
            let contrast = contrast(&mut window, &theme, "· Bob-db", 0.0);
            assert!(contrast >= 4.5, "{mode:?}, {theme}: {contrast}");
        }
    }
}

/// An SQL tab on a fake server that answers, with the worker in between.
struct Live {
    window: Window,
    server: Arc<FakeDatabase>,
    conn: ConnId,
    tab: u64,
}

impl Live {
    async fn new(driver: DriverKind, in_settings: Option<&str>) -> Self {
        let server = Arc::new(FakeDatabase::with_flavor(driver));
        let mut app = App::new(Ports {
            connector: Arc::new(FakeConnector::to(server.clone())),
            ..datadam_core::testing::ports()
        });
        app.motion.enabled = false;
        let mut connection = config(driver, "Bob-db", Normal);
        connection.save_password = false;
        connection.database = in_settings.map(str::to_string);
        let conn = add(&mut app, connection);
        let mut live = Self {
            window: Window::new(app, SIZE),
            server,
            conn,
            tab: 0,
        };
        let open = Action::OpenSql {
            conn,
            database: None,
            sql: String::new(),
        };
        live.window.update(Message::Do(open)).await;
        live.tab = live.window.app.active_tab.unwrap();
        live.choose(None).await;
        live
    }

    async fn choose(&mut self, database: Option<&str>) {
        let choice = datadam::app::DbChoice(database.map(str::to_string));
        let tab = self.tab;
        self.window.update(Message::SetDatabase(tab, choice)).await;
    }

    /// Runs `sql`, after which the server says that the session is there.
    async fn run(&mut self, sql: &str, then_in: Result<Option<&str>, DbError>) {
        *self.server.current_database.lock().unwrap() =
            then_in.map(|database| database.map(str::to_string));
        let tab = self.tab;
        let all = iced::widget::text_editor::Action::SelectAll;
        self.window.update(Message::Editor(tab, all)).await;
        let edit = iced::widget::text_editor::Edit::Paste(Arc::new(sql.to_string()));
        let edit = iced::widget::text_editor::Action::Edit(edit);
        self.window.update(Message::Editor(tab, edit)).await;
        let run = Message::Run { tab, script: true };
        self.window.update(run).await;
        assert!(!self.running(), "{sql} has an answer");
    }

    fn running(&self) -> bool {
        self.window.app.tab(self.tab).unwrap().kind.is_busy()
    }

    /// What the bar has between the name and the server.
    fn path(&self) -> String {
        let texts = self.window.texts();
        let bar = texts.iter().rposition(|t| t.starts_with("db.example.com"));
        let bar = &texts[..bar.expect("a server in the bar")];
        let name = bar.iter().rposition(|t| t == "Bob-db").unwrap();
        bar[name + 1..].join(" ")
    }

    fn questions(&self) -> usize {
        *self.server.database_questions.lock().unwrap()
    }
}

#[tokio::test]
async fn a_typed_use_is_shown() {
    for driver in [MySql, MariaDb] {
        let mut live = Live::new(driver, Some("shop")).await;
        assert_eq!(live.path(), "› shop", "from the settings, before any run");
        live.run("USE archive", Ok(Some("archive"))).await;
        assert_eq!(live.path(), "› archive");
        assert_eq!(live.questions(), 1);
        // Also when the script fails after it.
        *live.server.session_error.lock().unwrap() = Some(DbError::Query("no".into()));
        live.run("USE crm; SELECT nope", Ok(Some("crm"))).await;
        assert_eq!(live.path(), "› crm");
    }
}

#[tokio::test]
async fn none_after_a_choice_shows_where_the_session_still_is() {
    let mut live = Live::new(MySql, None).await;
    live.choose(Some("shop")).await;
    live.run("SELECT 1", Ok(None)).await;
    live.choose(None).await;
    assert_eq!(live.path(), "› shop", "before another run");
    live.run("SELECT 1", Ok(Some("shop"))).await;
    assert_eq!(live.path(), "› shop");

    // Only choosing one does nothing to the session.
    live.choose(Some("crm")).await;
    live.choose(None).await;
    assert_eq!(live.path(), "› shop");

    // Nobody asked, and it may not be there.
    for (sql, error) in [
        ("USE archive", None),
        ("SELECT nope", Some(DbError::Query("no".into()))),
    ] {
        live.choose(Some("shop")).await;
        *live.server.session_error.lock().unwrap() = error;
        live.run(sql, Ok(None)).await;
        assert_eq!(live.path(), "› shop", "the chosen one");
        live.choose(None).await;
        assert_eq!(live.path(), "› database unknown", "{sql}");
    }
}

#[tokio::test]
async fn no_database_says_so() {
    let mut live = Live::new(MariaDb, None).await;
    assert_eq!(live.path(), "› no database", "before any run");
    live.run("SELECT 1", Ok(None)).await;
    assert_eq!(live.path(), "› no database");
    // The one in the settings is no more.
    let mut live = Live::new(MariaDb, Some("shop")).await;
    live.run("SELECT 1", Ok(None)).await;
    assert_eq!(live.path(), "› no database");
}

#[tokio::test]
async fn a_failed_question_is_no_error_of_the_run() {
    let mut live = Live::new(MySql, Some("shop")).await;
    let failed = || Err(DbError::Query("question failed".into()));
    live.run("SELECT 1", failed()).await;
    assert_eq!(live.path(), "› database unknown");
    let app = &live.window.app;
    let datadam::app::TabKind::Sql(s) = &app.tab(live.tab).unwrap().kind else {
        panic!("an SQL tab");
    };
    assert_eq!(s.query.error, None);
    assert_eq!(s.query.results.len(), 1);
    let texts = live.window.texts();
    assert!(!texts.iter().any(|t| t.contains("question failed")));
    // The next answer is shown again.
    live.run("SELECT 1", Ok(Some("shop"))).await;
    assert_eq!(live.path(), "› shop");
}

#[tokio::test]
async fn a_new_session_starts_over() {
    let lost = || Some(DbError::Unreachable("gone".into()));
    // Lost in a run.
    let mut live = Live::new(MySql, Some("shop")).await;
    live.run("USE archive", Ok(Some("archive"))).await;
    *live.server.session_error.lock().unwrap() = lost();
    live.run("SELECT 1", Ok(Some("archive"))).await;
    assert_eq!(live.path(), "› shop", "lost in a run");
    assert_eq!(live.questions(), 1, "a session that is gone is not asked");
    assert_eq!(
        *live.server.sessions.lock().unwrap(),
        1,
        "nor opened for it"
    );

    // Lost in a commit.
    live.run("USE archive", Ok(Some("archive"))).await;
    live.run("START TRANSACTION", Ok(Some("archive"))).await;
    assert_eq!(live.path(), "› archive");
    *live.server.session_error.lock().unwrap() = lost();
    let end = Message::EndTransaction {
        tab: live.tab,
        commit: true,
    };
    live.window.update(end).await;
    assert_eq!(live.path(), "› shop", "lost in a commit");

    // Disconnected.
    live.run("USE archive", Ok(Some("archive"))).await;
    let disconnect = Action::Disconnect(live.conn);
    live.window.update(Message::Do(disconnect)).await;
    assert_eq!(live.path(), "› shop", "disconnected");

    // Never opened.
    *live.server.open_error.lock().unwrap() = lost();
    live.run("SELECT 1", Ok(Some("archive"))).await;
    assert_eq!(live.path(), "› shop", "never opened");
}

#[tokio::test]
async fn with_a_database_chosen_nothing_is_asked() {
    let mut live = Live::new(MySql, None).await;
    live.choose(Some("shop")).await;
    live.run("USE archive", Ok(Some("archive"))).await;
    live.run("SELECT 1", Ok(Some("archive"))).await;
    assert_eq!(live.questions(), 0);
    assert_eq!(live.path(), "› shop");
}

#[tokio::test]
async fn postgres_is_not_asked() {
    let mut live = Live::new(Postgres, Some("shop")).await;
    live.run("SET search_path TO crm", Ok(Some("crm"))).await;
    assert_eq!(live.questions(), 0);
    assert_eq!(live.path(), "› shop");
}

/// A run that is refused never reaches the session.
#[tokio::test]
async fn a_refused_run_changes_nothing() {
    let mut live = Live::new(MySql, Some("shop")).await;
    live.run("USE archive", Ok(Some("archive"))).await;
    let mut settings = live.window.app.config.get(live.conn).unwrap().clone();
    settings.mode = ReadOnly;
    live.window.app.config.upsert(settings);
    live.run("DROP TABLE t", Ok(Some("crm"))).await;
    assert_eq!(live.path(), "› archive");
    assert_eq!(live.questions(), 1);
}
