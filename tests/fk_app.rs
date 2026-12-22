//! Foreign key cache and peek window across connection events, driven
//! through `App::update` with worker responses fed in directly.

use datadam::app::{Action, App, Load, Message};
use datadam::config::{ConnId, ConnectionConfig, DriverKind};
use datadam::db::{Cell, ColumnMeta, ColumnOrigin, ForeignKey, ResultSet, ServerInfo};
use datadam::ui::fk_peek::PeekState;
use datadam::worker::Response;

fn app() -> App {
    static HOME: std::sync::Once = std::sync::Once::new();
    HOME.call_once(|| {
        let dir = std::env::temp_dir().join(format!("datadam-fk-app-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        unsafe { std::env::set_var("HOME", dir) };
    });
    App::new()
}

fn add_conn(app: &mut App) -> ConnId {
    let mut c = ConnectionConfig::new(DriverKind::MariaDb);
    c.name = "Shop".into();
    c.password = "secret".into();
    let id = c.id;
    app.config.upsert(c);
    id
}

fn connected(app: &mut App, id: ConnId) {
    let _ = app.update(Message::Worker(Response::Connected(
        id,
        Ok(ServerInfo {
            version: "11.4.5-MariaDB".into(),
            flavor: DriverKind::MariaDb,
        }),
    )));
}

/// Opens `shop.orders` with a `customer_id` column and returns the tab.
fn orders_tab(app: &mut App, id: ConnId) -> u64 {
    let _ = app.update(Message::Do(Action::OpenData {
        conn: id,
        database: "shop".into(),
        table: "orders".into(),
    }));
    let tab = app.active_tab.unwrap();
    let col = |n: &str| ColumnMeta {
        name: n.into(),
        type_name: "INT".into(),
        origin: Some(ColumnOrigin {
            database: "shop".into(),
            table: "orders".into(),
            column: n.into(),
        }),
    };
    let _ = app.update(Message::Worker(Response::QueryDone {
        tab,
        sql: "SELECT * FROM `shop`.`orders`".into(),
        result: Ok(vec![ResultSet {
            columns: vec![col("id"), col("customer_id")],
            rows: vec![vec![Cell::Text("1".into()), Cell::Text("7".into())]],
            truncated: false,
            affected_rows: 0,
            last_insert_id: None,
            elapsed: std::time::Duration::ZERO,
        }]),
    }));
    tab
}

fn shop_fks(app: &mut App, id: ConnId) {
    let _ = app.update(Message::Worker(Response::ForeignKeys(
        id,
        "shop".into(),
        Ok(vec![ForeignKey {
            name: "fk_customer".into(),
            table: "orders".into(),
            columns: vec!["customer_id".into()],
            ref_database: "shop".into(),
            ref_table: "customer".into(),
            ref_columns: vec!["id".into()],
        }]),
    )));
}

#[test]
fn refresh_reloads_foreign_keys_of_open_tabs() {
    let mut app = app();
    let id = add_conn(&mut app);
    connected(&mut app, id);
    let tab = orders_tab(&mut app, id);
    shop_fks(&mut app, id);
    assert!(app.links(tab)[1].is_some());

    let _ = app.update(Message::Do(Action::RefreshDatabases(id)));
    assert!(
        matches!(app.conns[&id].fks.get("shop"), Some(Load::Loading)),
        "open tab's foreign keys are asked for again"
    );
    shop_fks(&mut app, id);
    assert!(app.links(tab)[1].is_some());
}

#[test]
fn failed_connect_ends_waiting_foreign_key_loads_and_peeks() {
    let mut app = app();
    let id = add_conn(&mut app);
    connected(&mut app, id);
    let tab = orders_tab(&mut app, id);
    shop_fks(&mut app, id);

    // The connection has dropped: the peek and the refresh queue their
    // requests and reconnect, which fails.
    app.conns.get_mut(&id).unwrap().status = datadam::app::ConnStatus::Disconnected;
    let _ = app.update(Message::PeekCell {
        tab,
        row: 0,
        col: 1,
    });
    assert!(app.fk_peek.is_some());
    let _ = app.update(Message::Do(Action::RefreshDatabases(id)));
    let _ = app.update(Message::Worker(Response::Connected(
        id,
        Err("refused".into()),
    )));

    assert!(
        !matches!(app.conns[&id].fks.get("shop"), Some(Load::Loading)),
        "a load that will never be answered is not left loading"
    );
    let peek = app.fk_peek.as_ref().unwrap();
    assert!(
        !matches!(peek.current().state, PeekState::Loading),
        "the window does not spin forever"
    );
}

#[test]
fn open_table_stays_visible_for_a_wide_row() {
    let mut app = app();
    let id = add_conn(&mut app);
    connected(&mut app, id);
    let tab = orders_tab(&mut app, id);
    shop_fks(&mut app, id);
    let _ = app.update(Message::PeekCell {
        tab,
        row: 0,
        col: 1,
    });
    let peek = app.fk_peek.as_ref().unwrap().current().id;
    let columns = (0..40)
        .map(|i| ColumnMeta {
            name: format!("c{i}"),
            type_name: "INT".into(),
            origin: None,
        })
        .collect();
    let cells = (0..40).map(|i| Cell::Text(i.to_string())).collect();
    let _ = app.update(Message::Worker(Response::Referenced(
        peek,
        Ok(Some((columns, cells))),
    )));
    let mut ui = iced_test::Simulator::with_size(
        datadam::ui::style::settings(),
        (1280.0, 800.0),
        app.view(),
    );
    let bounds = ui
        .find("Open table")
        .expect("button exists")
        .visible_bounds()
        .expect("button visible");
    assert!(bounds.height > 10.0, "{bounds:?}");
}
