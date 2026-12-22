//! Table properties and the exact row count in the Structure tab, driven
//! through `App::update` with worker responses fed in directly.

use datadam::app::{Action, App, CountState, Load, Message, TabKind};
use datadam::config::{ConnectionConfig, DriverKind};
use datadam::db::{ServerInfo, TableKind, TableProps};
use datadam::worker::Response;

fn app() -> App {
    static HOME: std::sync::Once = std::sync::Once::new();
    HOME.call_once(|| {
        let dir = std::env::temp_dir().join(format!("datadam-info-app-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        unsafe { std::env::set_var("HOME", dir) };
    });
    App::new()
}

/// A connected app with the Structure tab of `shop.orders` open.
fn structure_tab() -> (App, u64) {
    let mut app = app();
    let mut c = ConnectionConfig::new(DriverKind::MariaDb);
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
    let _ = app.update(Message::Do(Action::OpenStructure {
        conn: id,
        database: "shop".into(),
        table: "orders".into(),
    }));
    let tab = app.active_tab.unwrap();
    (app, tab)
}

fn info(app: &App, tab: u64) -> (&Load<TableProps>, &CountState) {
    match &app.tab(tab).unwrap().kind {
        TabKind::Structure(s) => (&s.props, &s.count),
        _ => panic!("not a structure tab"),
    }
}

#[test]
fn properties_load_with_the_structure_tab() {
    let (mut app, tab) = structure_tab();
    assert!(matches!(info(&app, tab).0, Load::Loading));
    let props = TableProps {
        kind: TableKind::Table,
        rows_estimate: Some(1204),
        ..TableProps::default()
    };
    let _ = app.update(Message::Worker(Response::TableProps(
        tab,
        Ok(Box::new(props.clone())),
    )));
    assert!(matches!(info(&app, tab).0, Load::Ready(p) if *p == props));
}

#[test]
fn counting_rows_shows_progress_then_the_count() {
    let (mut app, tab) = structure_tab();
    assert!(matches!(info(&app, tab).1, CountState::Idle));
    let _ = app.update(Message::CountRows(tab));
    assert!(matches!(info(&app, tab).1, CountState::Counting));
    let _ = app.update(Message::Worker(Response::RowCount(tab, Ok(1231))));
    assert!(matches!(
        info(&app, tab).1,
        CountState::Done { rows: 1231, .. }
    ));
    let _ = app.update(Message::Worker(Response::RowCount(tab, Err("gone".into()))));
    assert!(matches!(info(&app, tab).1, CountState::Failed(e) if e == "gone"));
}

#[test]
fn answers_for_other_tabs_are_ignored() {
    let (mut app, tab) = structure_tab();
    let _ = app.update(Message::Worker(Response::RowCount(tab + 100, Ok(5))));
    let _ = app.update(Message::Worker(Response::TableProps(
        tab + 100,
        Ok(Box::default()),
    )));
    assert!(matches!(info(&app, tab).1, CountState::Idle));
    assert!(matches!(info(&app, tab).0, Load::Loading));
}

#[test]
fn the_navigator_estimate_is_known_per_table() {
    let (mut app, _) = structure_tab();
    let conn = app.config.connections[0].id;
    assert_eq!(app.table_estimate(conn, "shop", "orders"), None);
    let _ = app.update(Message::Worker(Response::Tables(
        conn,
        "shop".into(),
        Ok(vec![datadam::db::TableInfo {
            name: "orders".into(),
            kind: TableKind::Table,
            engine: Some("InnoDB".into()),
            rows_estimate: Some(1204),
            comment: String::new(),
        }]),
    )));
    assert_eq!(app.table_estimate(conn, "shop", "orders"), Some(1204));
    assert_eq!(app.table_estimate(conn, "shop", "other"), None);
}

#[test]
fn the_tab_counts_as_busy_while_loading_or_counting() {
    let (mut app, tab) = structure_tab();
    let _ = app.update(Message::Worker(Response::Structure(
        tab,
        Ok(datadam::db::TableStructure {
            columns: vec![],
            indexes: vec![],
            ddl: String::new(),
        }),
    )));
    assert!(
        app.tab(tab).unwrap().kind.is_busy(),
        "properties still loading"
    );
    let _ = app.update(Message::Worker(Response::TableProps(
        tab,
        Ok(Box::default()),
    )));
    assert!(!app.tab(tab).unwrap().kind.is_busy());
    let _ = app.update(Message::CountRows(tab));
    assert!(app.tab(tab).unwrap().kind.is_busy(), "counting");
}

#[test]
fn a_failed_reconnect_ends_counting_and_loading() {
    let (mut app, tab) = structure_tab();
    let conn = app.config.connections[0].id;
    app.conns.get_mut(&conn).unwrap().status = datadam::app::ConnStatus::Disconnected;
    let _ = app.update(Message::CountRows(tab));
    let _ = app.update(Message::Worker(Response::Connected(
        conn,
        Err("refused".into()),
    )));
    let (props, count) = info(&app, tab);
    assert!(matches!(count, CountState::Failed(_)), "{count:?}");
    assert!(matches!(props, Load::Failed(_)));
    let _ = app.update(Message::CountRows(tab));
    assert!(
        matches!(info(&app, tab).1, CountState::Counting),
        "can try again"
    );
}
