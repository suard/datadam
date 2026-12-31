//! What the app writes follows the dialect of the connection, driven through
//! `App::update` for a PostgreSQL connection.

use datadam::app::{Action, App, Message, TabKind};
use datadam::ui::row_editor::RowEditorMessage;
use datadam::worker::Response;
use datadam_core::domain::{Cell, ColumnMeta, ColumnOrigin, ForeignKey, ResultSet};
use datadam_core::domain::{ColumnInfo, IndexInfo, TableStructure};
use datadam_core::domain::{ConnId, ConnectionConfig, Dialect, DriverKind};
use datadam_core::ports::Database;
use datadam_core::testing::{FakeDatabase, script};

mod window;
use window::app_with;

/// An app connected to a PostgreSQL server, database `shop_db`.
fn app() -> (App, ConnId) {
    app_on(DriverKind::Postgres)
}

fn app_on(kind: DriverKind) -> (App, ConnId) {
    let mut app = app_with(datadam_core::testing::ports());
    let mut c = ConnectionConfig::new(kind);
    c.password = "secret".into();
    c.database = Some("shop_db".into());
    let id = c.id;
    app.config.upsert(c);
    let info = FakeDatabase::with_flavor(kind).server_info().clone();
    let _ = app.update(Message::Worker(Response::Connected(id, Ok(info))));
    (app, id)
}

/// Opens `shop.orders` with one row and returns the tab.
fn orders_tab(app: &mut App, id: ConnId) -> u64 {
    let _ = app.update(Message::Do(Action::OpenData {
        conn: id,
        database: "shop".into(),
        table: "orders".into(),
    }));
    let tab = app.active_tab.unwrap();
    let col = |n: &str| ColumnMeta {
        name: n.into(),
        type_name: "text".into(),
        origin: Some(ColumnOrigin {
            database: "shop".into(),
            table: "orders".into(),
            column: n.into(),
        }),
    };
    let _ = app.update(Message::Worker(Response::QueryDone {
        tab,
        sql: script(Dialect::MySql, ""),
        result: Ok(vec![ResultSet {
            columns: vec![col("id"), col("customer")],
            rows: vec![vec![Cell::Text("1".into()), Cell::Text(r"O'B\".into())]].into(),
            ..ResultSet::default()
        }]
        .into()),
        lost_session: false,
        in_transaction: None,
        session_database: None,
    }));
    tab
}

fn data_tab(app: &App) -> &datadam::app::DataTab {
    app.data_tab(app.active_tab.unwrap()).expect("a data tab")
}

#[test]
fn the_dialect_comes_from_the_saved_connection() {
    let (app, id) = app();
    assert_eq!(app.dialect(id), Dialect::Postgres);
}

#[test]
fn a_sql_tab_does_not_take_the_database_for_a_schema() {
    let (mut app, id) = app();
    let _ = app.update(Message::Do(Action::OpenSql {
        conn: id,
        database: None,
        sql: String::new(),
    }));
    let tab = app.tab(app.active_tab.unwrap()).unwrap();
    let TabKind::Sql(s) = &tab.kind else {
        panic!("a SQL tab")
    };
    assert_eq!(s.database, None);
}

#[test]
fn sorting_quotes_the_column() {
    let (mut app, id) = app();
    let tab = orders_tab(&mut app, id);
    let _ = app.update(Message::SortColumn(tab, 1));
    assert_eq!(data_tab(&app).order_by.text(), "\"customer\" ASC");
}

#[test]
fn a_peeked_row_opens_with_its_key_as_filter() {
    let (mut app, id) = app();
    let tab = orders_tab(&mut app, id);
    let _ = app.update(Message::Worker(Response::ForeignKeys {
        conn: id,
        round: 0,
        database: "shop".into(),
        result: Ok(vec![ForeignKey {
            name: "fk".into(),
            table: "orders".into(),
            columns: vec!["customer".into()],
            ref_database: "shop".into(),
            ref_table: "customer".into(),
            ref_columns: vec!["name".into()],
        }]),
    }));
    let _ = app.update(Message::PeekCell {
        tab,
        row: 0,
        col: 1,
    });
    let _ = app.update(Message::PeekOpenTable);
    assert_eq!(data_tab(&app).table, "customer");
    assert_eq!(data_tab(&app).filter.text(), r#""name" = E'O''B\\'"#);
}

#[test]
fn an_export_names_the_table() {
    let (mut app, id) = app();
    let tab = orders_tab(&mut app, id);
    let _ = app.update(Message::OpenExport(tab));
    let dialog = app.export_dialog.as_ref().expect("export dialog");
    assert_eq!(dialog.table, r#""shop"."orders""#);
}

fn column(name: &str, column_type: &str, key: &str) -> ColumnInfo {
    ColumnInfo {
        name: name.into(),
        column_type: column_type.into(),
        nullable: false,
        key: key.into(),
        default: None,
        extra: String::new(),
        comment: String::new(),
    }
}

/// Opens `shop.orders` with these columns, the first its key, and adds a row.
fn add_order(app: &mut App, id: ConnId, columns: Vec<ColumnInfo>) {
    let tab = orders_tab(app, id);
    let _ = app.update(Message::Worker(Response::Structure(
        tab,
        Ok(TableStructure {
            indexes: vec![IndexInfo {
                name: "orders_pkey".into(),
                unique: true,
                primary: true,
                columns: vec![columns[0].name.clone()],
                index_type: "btree".into(),
            }],
            columns,
            ddl: String::new(),
        }),
    )));
    let _ = app.update(Message::Do(Action::AddRow(tab)));
}

fn shows(app: &App, label: &str) -> bool {
    iced_test::Simulator::with_size(datadam::ui::style::settings(), (1280.0, 800.0), app.view())
        .find(label)
        .is_ok()
}

#[test]
fn the_row_editor_previews_the_statement() {
    let (mut app, id) = app();
    let columns = vec![column("id", "text", "PRI"), column("customer", "text", "")];
    add_order(&mut app, id, columns);
    assert!(app.row_editor.is_some(), "the primary key is recognised");
    // Nothing filled in: every column gets its default.
    assert!(shows(&app, r#"INSERT INTO "shop"."orders" DEFAULT VALUES"#));
}

#[test]
fn the_row_editor_writes_a_boolean_as_postgres_does() {
    let (mut app, id) = app();
    let columns = vec![
        column("id", "integer", "PRI"),
        column("paid", "boolean", ""),
    ];
    add_order(&mut app, id, columns);
    assert_eq!(app.row_editor.as_ref().unwrap().checkbox(1), Some(false));
    let _ = app.update(Message::RowEditor(RowEditorMessage::Bool(1, true)));
    assert!(shows(
        &app,
        r#"INSERT INTO "shop"."orders" ("paid") VALUES ('true')"#
    ));
}

#[test]
fn a_sql_tab_names_what_it_picks() {
    for (kind, shown, hidden) in [
        (DriverKind::Postgres, "Schema:", "Database:"),
        (DriverKind::MySql, "Database:", "Schema:"),
        (DriverKind::MariaDb, "Database:", "Schema:"),
    ] {
        let (mut app, id) = app_on(kind);
        let _ = app.update(Message::Do(Action::OpenSql {
            conn: id,
            database: None,
            sql: String::new(),
        }));
        assert!(shows(&app, shown), "{kind:?}");
        assert!(!shows(&app, hidden), "{kind:?}");
    }
}
