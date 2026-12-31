//! Foreign key cache and peek window across connection events, driven
//! through `App::update` with worker responses fed in directly.

mod window;

use datadam::app::{Action, App, Message};
use datadam::ui::fk_peek::PeekState;
use datadam::worker::Response;
use datadam_core::domain::{Cell, ColumnMeta, ColumnOrigin, ForeignKey, ResultSet, ServerInfo};
use datadam_core::domain::{ConnId, ConnectionConfig, DriverKind};

fn app() -> App {
    App::new(datadam_core::testing::ports())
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
        lost_session: false,
        in_transaction: None,
        session_database: None,
    }));
    tab
}

fn shop_fks(app: &mut App, id: ConnId) {
    let asked = app.conns[&id].round;
    late_shop_fks(app, id, asked);
}

/// The answer to what was asked in an earlier round.
fn late_shop_fks(app: &mut App, id: ConnId, asked: u64) {
    let _ = app.update(Message::Worker(Response::ForeignKeys {
        conn: id,
        round: asked,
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
        app.conns[&id].fks.is_loading("shop"),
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
        !app.conns[&id].fks.is_loading("shop"),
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

#[test]
fn late_foreign_keys_do_not_refill_a_cache_that_was_cleared() {
    for disconnect in [true, false] {
        let mut app = app();
        let id = add_conn(&mut app);
        connected(&mut app, id);
        let tab = orders_tab(&mut app, id);
        let asked = app.conns[&id].round;
        if disconnect {
            let _ = app.update(Message::Worker(Response::Disconnected(id)));
        } else {
            let _ = app.update(Message::Do(Action::RefreshDatabases(id)));
        }
        late_shop_fks(&mut app, id, asked);
        assert!(app.links(tab)[1].is_none(), "disconnect: {disconnect}");
        // After a refresh the new answer is still to come.
        assert_eq!(app.conns[&id].fks.is_loading("shop"), !disconnect);
        shop_fks(&mut app, id);
        assert!(app.links(tab)[1].is_some());
    }
}

#[test]
fn no_tooltip_covers_the_peek() {
    let mut app = app();
    app.motion.enabled = false;
    let id = add_conn(&mut app);
    connected(&mut app, id);
    let tab = orders_tab(&mut app, id);
    shop_fks(&mut app, id);
    let mut window = window::Window::new(app, (1280.0, 800.0));
    let tip = "Click to sort ascending";
    window.hover("customer_id");
    assert!(window.visible(tip).is_some());
    let _ = window.app.update(Message::PeekCell {
        tab,
        row: 0,
        col: 1,
    });
    assert!(window.app.fk_peek.is_some());
    window.redraw();
    assert!(window.visible(tip).is_none());
    window.hover("id");
    window.redraw();
    assert!(window.visible(tip).is_none());
}
