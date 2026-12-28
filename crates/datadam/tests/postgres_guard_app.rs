//! Every place where the app reads SQL does so in the dialect of the
//! connection. Each script here means something else in MySQL, so a call site
//! that forgets the dialect makes its test fail.

use datadam::app::{
    Action, App, MainPane, Menu, Message, OpenMenu, SqlTab, StructureView, TabKind,
};
use datadam::worker::Response;
use datadam_core::domain::{
    Cell, ColumnMeta, ConnId, ConnectionConfig, ConnectionMode, DriverKind, ResultSet,
    TableStructure,
};
use datadam_core::ports::Database;
use datadam_core::testing::FakeDatabase;
use datadam_core::usecase::transaction::Transaction;

/// An app connected to PostgreSQL in `mode`, with a SQL tab holding `sql`.
fn sql_app(mode: ConnectionMode, sql: &str) -> (App, ConnId, u64) {
    let mut app = App::new(datadam_core::testing::ports());
    let mut c = ConnectionConfig::new(DriverKind::Postgres);
    c.password = "secret".into();
    c.mode = mode;
    let id = c.id;
    app.config.upsert(c);
    let info = FakeDatabase::with_flavor(DriverKind::Postgres)
        .server_info()
        .clone();
    let _ = app.update(Message::Worker(Response::Connected(id, Ok(info))));
    let tab = open_sql(&mut app, id, sql);
    (app, id, tab)
}

fn open_sql(app: &mut App, conn: ConnId, sql: &str) -> u64 {
    let _ = app.update(Message::Do(Action::OpenSql {
        conn,
        database: None,
        sql: sql.into(),
    }));
    app.active_tab.unwrap()
}

fn sql_tab(app: &App, tab: u64) -> &SqlTab {
    match &app.tab(tab).unwrap().kind {
        TabKind::Sql(s) => s,
        _ => panic!("a SQL tab"),
    }
}

fn run(app: &mut App, tab: u64, script: bool) {
    let _ = app.update(Message::Run { tab, script });
}

/// The server answers the run of `sql`.
fn done(app: &mut App, tab: u64, sql: &str, result: ResultSet, in_transaction: bool) {
    let _ = app.update(Message::Worker(Response::QueryDone {
        tab,
        sql: sql.into(),
        result: Ok(vec![result]),
        lost_session: false,
        in_transaction: Some(in_transaction),
    }));
}

/// `decide_run`: MySQL reads one string that holds the DELETE.
#[test]
fn a_read_only_connection_refuses_what_postgres_reads_as_a_write() {
    let sql = r"SELECT 'a\'; DELETE FROM t; --'";
    let (mut app, _, tab) = sql_app(ConnectionMode::ReadOnly, sql);
    run(&mut app, tab, true);
    let query = &sql_tab(&app, tab).query;
    assert!(!query.running, "nothing is sent");
    let error = query.error.as_deref().expect("refused");
    assert!(error.contains("DELETE FROM t"), "{error}");
}

/// `decide_run`: only PostgreSQL has a CTE that deletes.
#[test]
fn a_cte_without_where_asks_first() {
    let sql = "WITH d AS (DELETE FROM t RETURNING *) SELECT * FROM d";
    let (mut app, _, tab) = sql_app(ConnectionMode::Normal, sql);
    run(&mut app, tab, true);
    let pending = app.confirm_run.as_ref().expect("asks first");
    assert_eq!(pending.unbounded, [sql]);
}

/// `sql_to_run`: MySQL takes the rest of the text for one statement.
#[test]
fn the_statement_under_the_cursor_ends_where_postgres_ends_it() {
    let first = r"DELETE FROM t WHERE a = 'x\'";
    let (mut app, _, tab) = sql_app(
        ConnectionMode::Cautious,
        &format!("{first}; DELETE FROM u WHERE b = 1; --'"),
    );
    run(&mut app, tab, false);
    assert_eq!(app.confirm_run.as_ref().expect("asks first").sql, first);
}

/// `sql_to_run`: without a space after the dashes MySQL sees no comment.
#[test]
fn a_script_with_only_a_comment_runs_nothing() {
    let (mut app, _, tab) = sql_app(ConnectionMode::Normal, "--nothing here");
    run(&mut app, tab, true);
    assert!(!sql_tab(&app, tab).query.running);
}

/// `begins_before`: MySQL's DDL commits anyway and gets no transaction.
#[test]
fn ddl_starts_a_transaction_in_manual_commit() {
    let (mut app, _, tab) = sql_app(ConnectionMode::Normal, "CREATE TABLE t (id int)");
    run(&mut app, tab, true);
    let tab = sql_tab(&app, tab);
    assert!(tab.query.running);
    assert!(tab.began);
}

/// `RunOutcome`: in MySQL the DDL commits what was open.
#[test]
fn ddl_joins_the_open_transaction() {
    let (mut app, _, tab) = sql_app(ConnectionMode::Normal, "SELECT 1");
    for sql in ["UPDATE t SET a = 1 WHERE id = 1", "ALTER TABLE t ADD c int"] {
        done(&mut app, tab, sql, ResultSet::default(), true);
    }
    // The first run was not begun by the app: the server reported it open.
    let expected = Transaction {
        open: true,
        statements: 2,
    };
    assert_eq!(sql_tab(&app, tab).tx, expected);
}

#[test]
fn select_in_sql_editor_quotes_the_table() {
    let (mut app, id, _) = sql_app(ConnectionMode::Normal, "");
    app.menu = Some(OpenMenu {
        menu: Menu::Table(id, "shop".into(), "Orders".into()),
        at: iced::Point::new(100.0, 100.0),
        opened: std::time::Instant::now(),
        submenu: None,
    });
    let mut ui = iced_test::Simulator::with_size(
        datadam::ui::style::settings(),
        (1280.0, 800.0),
        app.view(),
    );
    ui.click("SELECT in SQL editor").expect("the menu entry");
    let messages: Vec<Message> = ui.into_messages().collect();
    for message in messages {
        let _ = app.update(message);
    }
    let text = sql_tab(&app, app.active_tab.unwrap()).editor.text();
    assert_eq!(text.trim(), "SELECT *\nFROM \"Orders\"\nLIMIT 100;");
}

#[test]
fn an_export_of_a_query_quotes_its_made_up_table() {
    let (mut app, _, tab) = sql_app(ConnectionMode::Normal, "SELECT 1");
    let result = ResultSet {
        columns: vec![ColumnMeta {
            name: "a".into(),
            type_name: "int4".into(),
            origin: None,
        }],
        rows: vec![vec![Cell::Text("1".into())]],
        ..ResultSet::default()
    };
    done(&mut app, tab, "SELECT 1", result, false);
    let _ = app.update(Message::OpenExport(tab));
    let dialog = app.export_dialog.as_ref().expect("export dialog");
    assert_eq!(dialog.table, r#""result""#);
}

/// The DDL view of the Structure tab. Only the colours tell the dialects apart
/// there, so this compares pictures: the same DDL on either type of connection.
#[test]
fn the_ddl_view_colours_what_postgres_reads() {
    let same_picture = |ddl: &str| {
        let hash = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("ddl-view");
        for file in std::fs::read_dir(env!("CARGO_TARGET_TMPDIR")).unwrap() {
            let path = file.unwrap().path();
            if path
                .file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .starts_with("ddl-view")
            {
                std::fs::remove_file(path).unwrap();
            }
        }
        // The first picture is saved, the second compared with it.
        let same = [DriverKind::MySql, DriverKind::Postgres].map(|kind| {
            let app = ddl_view(kind, ddl);
            let mut ui = iced_test::Simulator::with_size(
                datadam::ui::style::settings(),
                (800.0, 500.0),
                app.view(),
            );
            ui.find("Copy DDL").expect("the DDL view");
            let picture = ui.snapshot(&iced::Theme::Dark).unwrap();
            picture.matches_hash(&hash).unwrap()
        });
        same[0] && same[1]
    };
    assert!(
        same_picture("CREATE TABLE t (id int)"),
        "nothing else differs"
    );
    // A name to PostgreSQL, a string to MySQL.
    assert!(!same_picture(r#"CREATE TABLE "t" (id int)"#));
}

/// The Structure tab on its DDL, filling the window: the navigator names the
/// type of the connection.
fn ddl_view(kind: DriverKind, ddl: &str) -> App {
    let mut app = App::new(datadam_core::testing::ports());
    app.motion.enabled = false;
    let mut c = ConnectionConfig::new(kind);
    c.name = "Shop".into();
    c.password = "secret".into();
    let id = c.id;
    app.config.upsert(c);
    let _ = app.update(Message::Do(Action::OpenStructure {
        conn: id,
        database: "shop".into(),
        table: "t".into(),
    }));
    let tab = app.active_tab.unwrap();
    let structure = TableStructure {
        columns: Vec::new(),
        indexes: Vec::new(),
        ddl: ddl.into(),
    };
    let _ = app.update(Message::Worker(Response::Structure(tab, Ok(structure))));
    let _ = app.update(Message::StructureView(tab, StructureView::Ddl));
    let (pane, _) = app
        .panes
        .iter()
        .find(|(_, p)| matches!(p, MainPane::Center))
        .expect("the tabs");
    let pane = *pane;
    app.panes.maximize(pane);
    app
}
