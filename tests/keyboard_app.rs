//! Keyboard navigation between panes, in the grid and in the navigator,
//! driven through `App::update` with worker responses fed in directly.

use datadam::app::{Action, ActivePane, App, GridSelection, Message};
use datadam::config::{ConnId, ConnectionConfig, DriverKind};
use datadam::db::{Cell, ColumnMeta, ResultSet, ServerInfo};
use datadam::worker::Response;
use iced::keyboard::key::Named;

fn app() -> App {
    static HOME: std::sync::Once = std::sync::Once::new();
    HOME.call_once(|| {
        let dir = std::env::temp_dir().join(format!("datadam-keys-app-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        unsafe { std::env::set_var("HOME", dir) };
    });
    App::new()
}

fn connected(app: &mut App) -> ConnId {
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
    id
}

fn result(rows: usize) -> ResultSet {
    let col = |n: &str| ColumnMeta {
        name: n.into(),
        type_name: "INT".into(),
        origin: None,
    };
    ResultSet {
        columns: vec![col("a"), col("b")],
        rows: (0..rows)
            .map(|i| vec![Cell::Text(i.to_string()), Cell::Text("x".into())])
            .collect(),
        truncated: false,
        affected_rows: 0,
        last_insert_id: None,
        elapsed: std::time::Duration::ZERO,
    }
}

fn finish(app: &mut App, tab: u64, rs: ResultSet) {
    let _ = app.update(Message::Worker(Response::QueryDone {
        tab,
        sql: "SELECT 1".into(),
        result: Ok(vec![rs]),
    }));
}

/// A connected app with a SQL tab showing `rows` rows of two columns.
fn sql_tab(rows: usize) -> (App, u64) {
    let mut app = app();
    let id = connected(&mut app);
    let _ = app.update(Message::Do(Action::OpenSql {
        conn: id,
        database: None,
        sql: String::new(),
    }));
    let tab = app.active_tab.unwrap();
    finish(&mut app, tab, result(rows));
    (app, tab)
}

fn key(app: &mut App, key: Named) {
    let _ = app.update(Message::NavKey { key, shift: false });
}

fn shift(app: &mut App, key: Named) {
    let _ = app.update(Message::NavKey { key, shift: true });
}

fn selection(app: &App, tab: u64) -> Option<GridSelection> {
    app.tab(tab).unwrap().kind.query().unwrap().selection
}

#[test]
fn tab_cycles_navigator_editor_grid_in_a_sql_tab() {
    let (mut app, _) = sql_tab(3);
    assert_eq!(app.active_pane(), ActivePane::Navigator);
    key(&mut app, Named::Tab);
    assert_eq!(app.active_pane(), ActivePane::Editor);
    key(&mut app, Named::Tab);
    assert_eq!(app.active_pane(), ActivePane::Grid);
    key(&mut app, Named::Tab);
    assert_eq!(app.active_pane(), ActivePane::Navigator);
}

#[test]
fn shift_tab_goes_back() {
    let (mut app, _) = sql_tab(3);
    shift(&mut app, Named::Tab);
    assert_eq!(app.active_pane(), ActivePane::Grid);
    shift(&mut app, Named::Tab);
    assert_eq!(app.active_pane(), ActivePane::Editor);
}

#[test]
fn without_tabs_only_the_navigator() {
    let mut app = app();
    key(&mut app, Named::Tab);
    assert_eq!(app.active_pane(), ActivePane::Navigator);
    assert_eq!(app.pane_order(), vec![ActivePane::Navigator]);
}

#[test]
fn grid_without_rows_is_skipped() {
    let (app, _) = sql_tab(0);
    assert_eq!(
        app.pane_order(),
        vec![ActivePane::Navigator, ActivePane::Editor]
    );
}

#[test]
fn closing_the_tab_falls_back_to_the_navigator() {
    let (mut app, tab) = sql_tab(3);
    let _ = app.update(Message::PaneClicked(ActivePane::Grid));
    assert_eq!(app.active_pane(), ActivePane::Grid);
    let _ = app.update(Message::Do(Action::CloseTab(tab)));
    assert_eq!(app.active_pane(), ActivePane::Navigator);
}

#[test]
fn esc_keeps_the_selection_unless_the_grid_is_active() {
    let (mut app, tab) = sql_tab(3);
    let _ = app.update(Message::CellPress {
        tab,
        row: 1,
        col: 1,
    });
    let _ = app.update(Message::MouseReleased);
    let _ = app.update(Message::PaneClicked(ActivePane::Editor));
    let _ = app.update(Message::Escape);
    assert!(selection(&app, tab).is_some());
    let _ = app.update(Message::PaneClicked(ActivePane::Grid));
    let _ = app.update(Message::Escape);
    assert!(selection(&app, tab).is_none());
}

fn cell(app: &App, tab: u64) -> ((usize, usize), (usize, usize)) {
    let s = selection(app, tab).expect("a selection");
    (s.anchor, s.focus)
}

fn grid_active(app: &mut App) {
    let _ = app.update(Message::PaneClicked(ActivePane::Grid));
}

#[test]
fn first_arrow_selects_the_top_left_cell() {
    let (mut app, tab) = sql_tab(3);
    grid_active(&mut app);
    key(&mut app, Named::ArrowDown);
    assert_eq!(cell(&app, tab), ((0, 0), (0, 0)));
}

#[test]
fn arrows_move_the_cell_and_stop_at_the_edges() {
    let (mut app, tab) = sql_tab(3);
    grid_active(&mut app);
    key(&mut app, Named::ArrowRight);
    key(&mut app, Named::ArrowRight);
    assert_eq!(cell(&app, tab), ((0, 1), (0, 1)));
    key(&mut app, Named::ArrowRight);
    assert_eq!(cell(&app, tab), ((0, 1), (0, 1)));
    for _ in 0..5 {
        key(&mut app, Named::ArrowDown);
    }
    assert_eq!(cell(&app, tab), ((2, 1), (2, 1)));
    key(&mut app, Named::ArrowUp);
    assert_eq!(cell(&app, tab), ((1, 1), (1, 1)));
    for _ in 0..3 {
        key(&mut app, Named::ArrowLeft);
    }
    assert_eq!(cell(&app, tab), ((1, 0), (1, 0)));
}

#[test]
fn shift_arrow_extends_from_the_anchor() {
    let (mut app, tab) = sql_tab(3);
    grid_active(&mut app);
    key(&mut app, Named::ArrowDown);
    shift(&mut app, Named::ArrowDown);
    shift(&mut app, Named::ArrowRight);
    assert_eq!(cell(&app, tab), ((0, 0), (1, 1)));
}

#[test]
fn arrow_after_a_new_result_starts_again() {
    let (mut app, tab) = sql_tab(3);
    grid_active(&mut app);
    let _ = app.update(Message::CellPress {
        tab,
        row: 2,
        col: 1,
    });
    let _ = app.update(Message::MouseReleased);
    finish(&mut app, tab, result(3));
    key(&mut app, Named::ArrowDown);
    assert_eq!(cell(&app, tab), ((0, 0), (0, 0)));
}

#[test]
fn arrows_do_nothing_when_the_navigator_is_active() {
    let (mut app, tab) = sql_tab(3);
    key(&mut app, Named::ArrowDown);
    assert!(selection(&app, tab).is_none());
}

fn set_scroll(app: &mut App, tab: u64, height: f32) {
    let t = app.tabs.iter_mut().find(|t| t.id == tab).unwrap();
    if let datadam::app::TabKind::Sql(s) = &mut t.kind {
        s.query.scroll.height = height;
        s.query.scroll.width = 400.0;
    }
}

#[test]
fn moving_below_the_viewport_scrolls() {
    let (mut app, tab) = sql_tab(3);
    set_scroll(&mut app, tab, 48.0);
    grid_active(&mut app);
    key(&mut app, Named::ArrowDown);
    key(&mut app, Named::ArrowDown);
    key(&mut app, Named::ArrowDown);
    let q = app.tab(tab).unwrap().kind.query().unwrap();
    // Row 2 ends at 3 × 24 = 72; the 48 px viewport then starts at 24.
    assert_eq!(q.scroll.y, 24.0);
    key(&mut app, Named::ArrowUp);
    key(&mut app, Named::ArrowUp);
    let q = app.tab(tab).unwrap().kind.query().unwrap();
    assert_eq!(q.scroll.y, 0.0);
}
