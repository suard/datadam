//! A connection whose type is changed while it is connecting. The server that
//! answers then speaks another dialect than the app reads SQL in, so nothing
//! may run on it.

use std::sync::Arc;

use datadam::app::{Action, App, ConnStatus, CountState, Load, Message, SqlTab, TabKind};
use datadam::ui::connection_dialog::DialogMessage;
use datadam::ui::row_editor::Status;
use datadam::worker::{DriverConnector, Response};
use datadam_core::domain::{
    Cell, ColumnInfo, ConnId, DriverKind, IndexInfo, ResultSet, TableStructure,
};
use datadam_core::ports::{Database, Ports};
use datadam_core::testing::{FakeConnector, FakeDatabase, column_meta};
use iced::Task;

use crate::window::{add_connection, app_with, query_done, settle_task as settle};

struct Servers {
    mysql: Arc<FakeDatabase>,
    postgres: Arc<FakeDatabase>,
}

/// An app with one saved MySQL connection, and a server of each type.
fn app() -> (App, ConnId, Servers) {
    let servers = Servers {
        mysql: Arc::new(FakeDatabase::with_flavor(DriverKind::MySql)),
        postgres: Arc::new(FakeDatabase::with_flavor(DriverKind::Postgres)),
    };
    let mut app = app_with(Ports {
        connector: Arc::new(DriverConnector {
            mysql: Arc::new(FakeConnector::to(servers.mysql.clone())),
            postgres: Arc::new(FakeConnector::to(servers.postgres.clone())),
        }),
        ..datadam_core::testing::ports()
    });
    let id = add_connection(&mut app, DriverKind::MySql);
    (app, id, servers)
}

fn open_sql(app: &mut App, conn: ConnId, sql: &str) -> (u64, Task<Message>) {
    let task = app.update(Message::Do(Action::OpenSql {
        conn,
        database: None,
        sql: sql.into(),
    }));
    (app.active_tab.unwrap(), task)
}

fn sql_tab(app: &App, tab: u64) -> &SqlTab {
    match &app.tab(tab).unwrap().kind {
        TabKind::Sql(s) => s,
        _ => panic!("a SQL tab"),
    }
}

/// Picks PostgreSQL in the connection dialog and saves.
fn change_to_postgres(app: &mut App, id: ConnId) -> Task<Message> {
    let _ = app.update(Message::Do(Action::EditConnection(id)));
    let _ = app.update(Message::Dialog(DialogMessage::Driver(DriverKind::Postgres)));
    app.update(Message::Dialog(DialogMessage::Save))
}

/// The answer of a server of this type to a connect.
fn answer(app: &mut App, id: ConnId, flavor: DriverKind) -> Task<Message> {
    let info = FakeDatabase::with_flavor(flavor).server_info().clone();
    app.update(Message::Worker(Response::Connected(id, Ok(info))))
}

fn assert_says_connect_again(error: &str) {
    assert!(error.contains("PostgreSQL"), "{error}");
    assert!(error.contains("MySQL"), "{error}");
    assert!(error.contains("onnect again"), "{error}");
}

#[tokio::test]
async fn nothing_runs_on_a_server_of_the_type_from_before() {
    let (mut app, id, servers) = app();
    // To MySQL this has no WHERE, to PostgreSQL it does.
    let sql = "DELETE FROM t # WHERE id = 1";
    let (tab, connecting) = open_sql(&mut app, id, sql);
    let saved = change_to_postgres(&mut app, id);
    // This one waits for the connection.
    let waiting = crate::window::run_sql(&mut app, tab, true);
    assert!(sql_tab(&app, tab).query.running && sql_tab(&app, tab).began);

    settle(&mut app, saved).await;
    settle(&mut app, waiting).await;
    settle(&mut app, connecting).await;

    let nothing: [&str; 0] = [];
    assert_eq!(*servers.mysql.executed.lock().unwrap(), nothing);
    let s = sql_tab(&app, tab);
    assert!(!s.query.running, "no longer waits");
    assert!(!s.began && !s.tx.open, "no transaction");
    assert_says_connect_again(s.query.error_text().expect("says why"));
    assert!(matches!(app.conns[&id].status, ConnStatus::Disconnected));

    // Running again connects to the server that was saved.
    let again = crate::window::run_sql(&mut app, tab, true);
    settle(&mut app, again).await;
    assert_eq!(*servers.mysql.executed.lock().unwrap(), nothing);
    assert_eq!(
        *servers.postgres.executed.lock().unwrap(),
        ["START TRANSACTION", sql]
    );
    assert!(sql_tab(&app, tab).tx.open);
}

/// Closing takes a moment, and what the user runs then must not wait forever.
#[test]
fn a_run_while_the_connection_closes_does_not_stay_waiting() {
    let (mut app, id, _) = app();
    let (tab, _) = open_sql(&mut app, id, "UPDATE t SET a = 1 WHERE id = 1");
    let _ = change_to_postgres(&mut app, id);
    let _ = answer(&mut app, id, DriverKind::MySql);
    assert!(!app.conns[&id].is_connected());

    // This one makes a new connection, which is not used either.
    let _ = crate::window::run_sql(&mut app, tab, true);
    let _ = app.update(Message::Worker(Response::Disconnected(id)));
    assert!(sql_tab(&app, tab).query.running, "that was the older one");
    let _ = answer(&mut app, id, DriverKind::MySql);
    let s = sql_tab(&app, tab);
    assert!(!s.query.running && !s.began && !s.tx.open);
    let error = s.query.error_text().expect("says why");
    assert!(error.contains("onnect again"), "{error}");
}

/// What the user was told had failed must not run after all.
#[tokio::test]
async fn a_run_that_failed_to_connect_is_not_sent_by_the_next_connect() {
    let (mut app, id, servers) = app();
    let (tab, _) = open_sql(&mut app, id, "DELETE FROM t WHERE id = 1");
    let _ = crate::window::run_sql(&mut app, tab, true);
    let failed = Response::Connected(id, Err("No answer".into()));
    let _ = app.update(Message::Worker(failed));
    assert!(sql_tab(&app, tab).query.error.is_some());

    let connecting = app.update(Message::Do(Action::Connect(id)));
    settle(&mut app, connecting).await;
    assert!(app.conns[&id].is_connected());
    let sent = servers.mysql.executed.lock().unwrap().clone();
    assert!(sent.is_empty(), "{sent:?}");
}

/// Everything that can wait for a connection hears that it is not coming.
#[test]
fn no_other_request_stays_waiting() {
    let (mut app, id, _) = app();
    let _ = app.update(Message::Do(Action::Connect(id)));
    let _ = answer(&mut app, id, DriverKind::MySql);
    let data = loaded_data_tab(&mut app, id);
    let _ = app.update(Message::Do(Action::Disconnect(id)));

    // The first of these connects; all of them wait.
    let _ = app.update(Message::Do(Action::DeleteRow(data, 0)));
    let _ = app.update(Message::ConfirmDelete);
    let _ = app.update(Message::Do(Action::EditRow(data, 0)));
    let _ = app.update(Message::Do(Action::OpenData {
        conn: id,
        database: "shop".into(),
        table: "other".into(),
    }));
    let other = app.active_tab.unwrap();
    let _ = app.update(Message::Do(Action::OpenStructure {
        conn: id,
        database: "shop".into(),
        table: "orders".into(),
    }));
    let structure = app.active_tab.unwrap();
    let _ = app.update(Message::CountRows(structure));
    assert!(app.deleting.is_some());

    let _ = change_to_postgres(&mut app, id);
    let _ = answer(&mut app, id, DriverKind::MySql);

    assert!(
        app.deleting.is_none() && app.confirm_delete.is_none(),
        "the delete"
    );
    let editor = app.row_editor.as_ref().expect("stays open, to show why");
    let Status::LoadFailed(e) = &editor.status else {
        panic!("the row editor still loads");
    };
    assert_says_connect_again(e);
    let TabKind::Data(d) = &app.tab(other).unwrap().kind else {
        panic!("a data tab");
    };
    assert!(!d.query.running, "the rows");
    assert!(matches!(d.structure, Load::Failed(_)), "their structure");
    let TabKind::Structure(s) = &app.tab(structure).unwrap().kind else {
        panic!("a structure tab");
    };
    assert!(matches!(s.structure, Load::Failed(_)), "the structure");
    assert!(matches!(s.props, Load::Failed(_)), "the properties");
    assert!(matches!(s.count, CountState::Failed(_)), "the row count");
}

/// They speak the same dialect: that stays a notice.
#[test]
fn a_mariadb_server_on_a_mysql_connection_is_used() {
    let (mut app, id, _) = app();
    let _ = app.update(Message::Do(Action::Connect(id)));
    let _ = answer(&mut app, id, DriverKind::MariaDb);
    assert!(app.conns[&id].is_connected());
}

/// A data tab showing one row that can be edited.
fn loaded_data_tab(app: &mut App, conn: ConnId) -> u64 {
    let _ = app.update(Message::Do(Action::OpenData {
        conn,
        database: "shop".into(),
        table: "orders".into(),
    }));
    let tab = app.active_tab.unwrap();
    let structure = TableStructure {
        columns: vec![ColumnInfo {
            name: "id".into(),
            column_type: "int".into(),
            nullable: false,
            key: "PRI".into(),
            default: None,
            extra: String::new(),
            comment: String::new(),
        }],
        indexes: vec![IndexInfo {
            name: "PRIMARY".into(),
            unique: true,
            primary: true,
            index_type: "BTREE".into(),
            columns: vec!["id".into()],
        }],
        ddl: String::new(),
    };
    let _ = app.update(Message::Worker(Response::Structure(tab, Ok(structure))));
    let rows = ResultSet {
        columns: vec![column_meta("id", "INT")],
        rows: vec![vec![Cell::Text("1".into())]].into(),
        ..ResultSet::default()
    };
    let _ = app.update(query_done(tab, "SELECT", Ok(vec![rows])));
    assert!(app.rows_editable(tab).is_ok());
    tab
}
