//! The back and forward buttons of the mouse, driven through `App::update`.

use datadam::app::{Action, App, Clause, ClauseEdit, Message, TabKind};
use datadam::worker::Response;
use datadam_core::domain::{
    Cell, ColumnMeta, ColumnOrigin, Dialect, ForeignKey, ResultSet, ServerInfo,
};
use datadam_core::domain::{ConnId, ConnectionConfig, DriverKind};
use datadam_core::testing::script;
use iced::widget::text_editor;

mod window;
use window::app_with;

fn app() -> (App, ConnId) {
    let mut app = app_with(datadam_core::testing::ports());
    let mut c = ConnectionConfig::new(DriverKind::MariaDb);
    c.name = "Shop".into();
    c.password = "secret".into();
    let id = c.id;
    app.config.upsert(c);
    let _ = app.update(Message::Worker(Response::Connected(
        id,
        Ok(ServerInfo {
            version: "11.4.5-MariaDB".into(),
            flavor: DriverKind::MariaDb,
        }),
    )));
    (app, id)
}

/// Opens a table of `shop`, without its rows.
fn open(app: &mut App, conn: ConnId, table: &str) -> u64 {
    let _ = app.update(Message::Do(Action::OpenData {
        conn,
        database: "shop".into(),
        table: table.into(),
    }));
    app.active_tab.unwrap()
}

/// The rows of a tab arrive: one, with a `customer_id` of 7.
fn load(app: &mut App, tab: u64) {
    let column = ColumnMeta {
        name: "customer_id".into(),
        type_name: "INT".into(),
        origin: Some(ColumnOrigin {
            database: "shop".into(),
            table: "orders".into(),
            column: "customer_id".into(),
        }),
    };
    let _ = app.update(Message::Worker(Response::QueryDone {
        session_database: None,
        tab,
        sql: script(Dialect::MySql, "SELECT"),
        result: Ok(vec![ResultSet {
            columns: vec![column],
            rows: vec![vec![Cell::Text("7".into())]].into(),
            truncated: false,
            affected_rows: 0,
            last_insert_id: None,
            elapsed: std::time::Duration::ZERO,
        }]
        .into()),
        lost_session: false,
        in_transaction: None,
    }));
}

fn filter_on(app: &mut App, tab: u64, filter: &str) {
    for action in [
        text_editor::Action::SelectAll,
        text_editor::Action::Edit(match filter {
            "" => text_editor::Edit::Delete,
            _ => text_editor::Edit::Paste(std::sync::Arc::new(filter.into())),
        }),
    ] {
        let _ = app.update(Message::Clause {
            tab,
            clause: Clause::Where,
            edit: ClauseEdit::Do(action),
        });
    }
    let _ = app.update(Message::Do(Action::ReloadData(tab)));
    load(app, tab);
}

fn peek(app: &mut App, conn: ConnId, tab: u64) {
    let round = app.conns[&conn].round;
    let _ = app.update(Message::Worker(Response::ForeignKeys {
        conn,
        round,
        database: "shop".into(),
        result: Ok(vec![ForeignKey {
            name: "fk_customer".into(),
            table: "orders".into(),
            columns: vec!["customer_id".into()],
            ref_database: "shop".into(),
            ref_table: "customer".into(),
            ref_columns: vec!["id".into()],
        }]),
    }));
    let _ = app.update(Message::PeekCell {
        tab,
        row: 0,
        col: 0,
    });
    assert!(app.fk_peek.is_some());
}

fn back(app: &mut App) {
    let _ = app.update(Message::Navigate { forward: false });
}

fn forward(app: &mut App) {
    let _ = app.update(Message::Navigate { forward: true });
}

/// The filter of a data tab, and whether it is loading.
fn state(app: &App, tab: u64) -> (String, bool) {
    match &app.tab(tab).unwrap().kind {
        TabKind::Data(d) => (d.filter.text().to_string(), d.query.running),
        _ => panic!("not a data tab"),
    }
}

#[test]
fn back_and_forth_after_opening_a_reference_in_an_open_table() {
    let (mut app, conn) = app();
    let customer = open(&mut app, conn, "customer");
    load(&mut app, customer);
    let orders = open(&mut app, conn, "orders");
    load(&mut app, orders);
    peek(&mut app, conn, orders);
    let _ = app.update(Message::PeekOpenTable);
    load(&mut app, customer);
    let followed = state(&app, customer).0.to_string();
    assert!(followed.contains('7'), "{followed}");

    back(&mut app);
    assert_eq!(app.active_tab, Some(orders));
    assert!(!state(&app, orders).1, "its rows are still there");
    back(&mut app);
    assert_eq!(app.active_tab, Some(customer));
    assert_eq!(state(&app, customer), ("".into(), true));
    load(&mut app, customer);
    back(&mut app);
    assert_eq!(app.active_tab, Some(customer), "nothing before it");

    forward(&mut app);
    assert_eq!(app.active_tab, Some(orders));
    forward(&mut app);
    assert_eq!(app.active_tab, Some(customer));
    assert_eq!(state(&app, customer), (followed.clone(), true));
}

#[test]
fn back_from_the_first_row_of_a_peek_closes_it() {
    let (mut app, conn) = app();
    open(&mut app, conn, "customer");
    let orders = open(&mut app, conn, "orders");
    load(&mut app, orders);
    peek(&mut app, conn, orders);
    back(&mut app);
    assert!(app.fk_peek.is_none());
    assert_eq!(app.active_tab, Some(orders), "one step at a time");
}

#[test]
fn filters_of_one_table_are_places_and_a_new_one_drops_the_way_forward() {
    let (mut app, conn) = app();
    let tab = open(&mut app, conn, "orders");
    load(&mut app, tab);
    filter_on(&mut app, tab, "id = 1");
    filter_on(&mut app, tab, "id = 2");
    back(&mut app);
    assert_eq!(state(&app, tab), ("id = 1".into(), true));

    // Still loading: this waits, and does not lose the way.
    back(&mut app);
    assert_eq!(state(&app, tab), ("id = 1".into(), true));
    load(&mut app, tab);
    back(&mut app);
    assert_eq!(state(&app, tab), ("".into(), true));
    load(&mut app, tab);

    filter_on(&mut app, tab, "id = 3");
    forward(&mut app);
    assert_eq!(state(&app, tab), ("id = 3".into(), false));
}

#[test]
fn closed_tabs_are_skipped() {
    let (mut app, conn) = app();
    let a = open(&mut app, conn, "a");
    let b = open(&mut app, conn, "b");
    let c = open(&mut app, conn, "c");
    let _ = app.update(Message::Do(Action::CloseTab(b)));
    assert_eq!(app.active_tab, Some(c));
    back(&mut app);
    assert_eq!(app.active_tab, Some(a));
    forward(&mut app);
    assert_eq!(app.active_tab, Some(c));
}

#[test]
fn a_dialog_holds_the_buttons() {
    let (mut app, conn) = app();
    open(&mut app, conn, "a");
    let b = open(&mut app, conn, "b");
    let _ = app.update(Message::Do(Action::NewConnection(DriverKind::MariaDb)));
    back(&mut app);
    assert_eq!(app.active_tab, Some(b));
    assert!(app.dialog.is_some());
}
