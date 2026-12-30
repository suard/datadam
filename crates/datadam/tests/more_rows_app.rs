//! Scrolling gets more rows of a query from the server, which can have them in
//! another order by then.

mod window;

use std::sync::Arc;
use std::time::Instant;

use datadam::app::{Action, App, Message, QueryState, TabKind};
use datadam::worker::Response;
use datadam_core::domain::{Cell, ColumnMeta, ConnectionConfig, Dialect, DriverKind, ResultSet};
use datadam_core::ports::Ports;
use datadam_core::testing::{FakeConnector, FakeDatabase, script};
use window::{Window, app_with};

/// A part of a result, with these numbers.
fn part(numbers: impl Iterator<Item = u32>) -> ResultSet {
    ResultSet {
        columns: vec![ColumnMeta {
            name: "id".into(),
            type_name: "INT".into(),
            origin: None,
        }],
        rows: numbers
            .map(|n| vec![Cell::Text(n.to_string())])
            .collect::<Vec<_>>()
            .into(),
        truncated: true,
        ..ResultSet::default()
    }
}

fn query(app: &mut App) -> &mut QueryState {
    match &mut app.tabs[0].kind {
        TabKind::Sql(s) => &mut s.query,
        _ => panic!("a SQL tab"),
    }
}

#[tokio::test]
async fn more_rows_are_compared_with_those_in_view() {
    for (first, same) in [(0, true), (1, false)] {
        let mut db = FakeDatabase::default();
        db.result = part(0..2_500);
        let mut app = app_with(Ports {
            connector: Arc::new(FakeConnector::to(Arc::new(db))),
            ..datadam_core::testing::ports()
        });
        let mut cfg = ConnectionConfig::new(DriverKind::MariaDb);
        cfg.password = "secret".into();
        let conn = cfg.id;
        app.config.upsert(cfg);
        let mut window = Window::new(app, (800.0, 600.0));
        let open = Action::OpenSql {
            conn,
            database: None,
            sql: "SELECT id FROM t".into(),
        };
        window.update(Message::Do(open)).await;
        let tab = window.app.active_tab.unwrap();
        window.update(Message::Run { tab, script: false }).await;

        // The first 1,000, of which one is selected.
        let page = Message::Worker(Response::QueryDone {
            tab,
            sql: script(Dialect::MySql, "SELECT id FROM t"),
            result: Ok(vec![part(first..first + 1_000)]),
            lost_session: false,
            in_transaction: None,
            session_database: None,
            goes_on: true,
        });
        window.update(page).await;
        let cell = Message::CellPress {
            tab,
            row: 7,
            col: 0,
        };
        window.update(cell).await;
        window.app.toasts.clear();

        let q = query(&mut window.app);
        (q.scroll.y, q.scroll.height) = (20_000.0, 400.0);
        // It is asked in the first frame and sent in the next one.
        for _ in 0..2 {
            window.update(Message::Frame(Instant::now())).await;
        }
        let q = query(&mut window.app);
        assert!(!q.running);
        assert_eq!(q.selected_result().unwrap().rows.len(), 2_500);
        assert_eq!(q.selection.is_some(), same);
        let said = window.app.toasts.iter().map(|t| t.title.as_str());
        let expect: &[&str] = if same {
            &[]
        } else {
            &["The rows changed place"]
        };
        assert_eq!(said.collect::<Vec<_>>(), expect);
    }
}
