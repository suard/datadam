//! What the app writes follows the dialect of the connection, driven through
//! `App::update` for a PostgreSQL connection.

use datadam::app::{Action, App, Message, TabKind};
use datadam::worker::Response;
use datadam_core::domain::{Cell, ColumnMeta, ColumnOrigin, ForeignKey, ResultSet};
use datadam_core::domain::{ColumnInfo, IndexInfo, TableStructure};
use datadam_core::domain::{ConnId, ConnectionConfig, Dialect, DriverKind};
use datadam_core::ports::Database;
use datadam_core::testing::FakeDatabase;

/// An app connected to a PostgreSQL server, database `shop_db`.
fn app() -> (App, ConnId) {
    let mut app = App::new(datadam_core::testing::ports());
    let mut c = ConnectionConfig::new(DriverKind::Postgres);
    c.password = "secret".into();
    c.database = Some("shop_db".into());
    let id = c.id;
    app.config.upsert(c);
    let info = FakeDatabase::with_flavor(DriverKind::Postgres)
        .server_info()
        .clone();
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
        sql: String::new(),
        result: Ok(vec![ResultSet {
            columns: vec![col("id"), col("customer")],
            rows: vec![vec![Cell::Text("1".into()), Cell::Text(r"O'B\".into())]],
            ..ResultSet::default()
        }]),
        lost_session: false,
        in_transaction: None,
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
    assert_eq!(data_tab(&app).order_by, "\"customer\" ASC");
}

#[test]
fn a_peeked_row_opens_with_its_key_as_filter() {
    let (mut app, id) = app();
    let tab = orders_tab(&mut app, id);
    let _ = app.update(Message::Worker(Response::ForeignKeys(
        id,
        "shop".into(),
        Ok(vec![ForeignKey {
            name: "fk".into(),
            table: "orders".into(),
            columns: vec!["customer".into()],
            ref_database: "shop".into(),
            ref_table: "customer".into(),
            ref_columns: vec!["name".into()],
        }]),
    )));
    let _ = app.update(Message::PeekCell {
        tab,
        row: 0,
        col: 1,
    });
    let _ = app.update(Message::PeekOpenTable);
    assert_eq!(data_tab(&app).table, "customer");
    assert_eq!(data_tab(&app).filter, r#""name" = E'O''B\\'"#);
}

#[test]
fn an_export_names_the_table() {
    let (mut app, id) = app();
    let tab = orders_tab(&mut app, id);
    let _ = app.update(Message::OpenExport(tab));
    let dialog = app.export_dialog.as_ref().expect("export dialog");
    assert_eq!(dialog.table, r#""shop"."orders""#);
}

#[test]
fn the_row_editor_previews_the_statement() {
    let (mut app, id) = app();
    let tab = orders_tab(&mut app, id);
    let column = |name: &str, key: &str| ColumnInfo {
        name: name.into(),
        column_type: "text".into(),
        nullable: false,
        key: key.into(),
        default: None,
        extra: String::new(),
        comment: String::new(),
    };
    let _ = app.update(Message::Worker(Response::Structure(
        tab,
        Ok(TableStructure {
            columns: vec![column("id", "PRI"), column("customer", "")],
            indexes: vec![IndexInfo {
                name: "orders_pkey".into(),
                unique: true,
                primary: true,
                columns: vec!["id".into()],
                index_type: "btree".into(),
            }],
            ddl: String::new(),
        }),
    )));
    let _ = app.update(Message::Do(Action::AddRow(tab)));
    assert!(app.row_editor.is_some(), "the primary key is recognised");
    // Nothing filled in: every column gets its default.
    let mut ui = iced_test::Simulator::with_size(
        datadam::ui::style::settings(),
        (1280.0, 800.0),
        app.view(),
    );
    assert!(
        ui.find(r#"INSERT INTO "shop"."orders" DEFAULT VALUES"#)
            .is_ok()
    );
}
