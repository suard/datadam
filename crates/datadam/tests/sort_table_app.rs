//! Sorting an open table: its rows stay in view until the sorted ones are there.

mod window;

use std::time::Duration;

use datadam::app::{Action, App, DataTab, Load, Menu, Message, TabKind, grid_body_id};
use datadam::worker::{Response, TabId};
use datadam_core::domain::{
    Cell, ColumnInfo, ColumnMeta, ConnectionConfig, DriverKind, IndexInfo, ResultSet,
    TableStructure,
};
use iced::advanced::widget::operation::scrollable::AbsoluteOffset;
use iced::widget::operation;
use iced::{Point, Rectangle, Size, Theme};
use iced_test::futures::futures::executor::block_on;
use window::Window;

const WORKING: &str = "Running query…";
const COLUMNS: usize = 12;
const ROWS: usize = 100;

/// A table that was opened a while ago, with animations on.
fn window() -> (Window, TabId) {
    let mut app = App::new(datadam_core::testing::ports());
    app.motion.enabled = true;
    let mut c = ConnectionConfig::new(DriverKind::MySql);
    c.password = "secret".into();
    let conn = c.id;
    app.config.upsert(c);
    let _ = app.update(Message::Do(Action::OpenData {
        conn,
        database: "shop".into(),
        table: "orders".into(),
    }));
    let tab = app.active_tab.unwrap();
    let structure = TableStructure {
        columns: vec![ColumnInfo {
            name: "column 0".into(),
            column_type: "int".into(),
            nullable: false,
            key: "PRI".into(),
            default: None,
            extra: String::new(),
            comment: String::new(),
        }],
        indexes: vec![IndexInfo {
            name: "PRIMARY".into(),
            columns: vec!["column 0".into()],
            unique: true,
            primary: true,
            index_type: "BTREE".into(),
        }],
        ddl: String::new(),
    };
    let _ = app.update(Message::Worker(Response::Structure(tab, Ok(structure))));
    let _ = app.update(answer(tab, Ok(rows("old"))));
    // That was a while ago: its animation is over.
    let open = app.tabs.iter_mut().find(|t| t.id == tab);
    if let Some(TabKind::Data(d)) = open.map(|t| &mut t.kind) {
        d.query.finished = None;
    }
    (Window::new(app, (1200.0, 700.0)), tab)
}

fn rows(value: &str) -> ResultSet {
    let column = |i: usize| ColumnMeta {
        name: format!("column {i}"),
        type_name: "text".into(),
        origin: None,
    };
    let row = |r: usize| {
        (0..COLUMNS)
            .map(|c| Cell::Text(format!("{value} value {r} {c}")))
            .collect()
    };
    ResultSet {
        columns: (0..COLUMNS).map(column).collect(),
        rows: (0..ROWS).map(row).collect(),
        ..ResultSet::default()
    }
}

fn answer(tab: TabId, result: Result<ResultSet, String>) -> Message {
    Message::Worker(Response::QueryDone {
        tab,
        sql: "SELECT * FROM orders".into(),
        result: result.map(|rs| vec![rs]).map_err(Into::into),
        lost_session: false,
        in_transaction: None,
        session_database: None,
    })
}

fn wait(window: &mut Window, ms: u64) {
    window.app.motion.now += Duration::from_millis(ms);
}

fn sort(window: &mut Window, tab: TabId, column: usize) {
    let _ = window.app.update(Message::SortColumn(tab, column));
    assert!(data(window, tab).query.running);
}

/// Handles where the grid says it is with the next frame.
fn follow_scroll(window: &mut Window) {
    window.tasks.clear();
    window.frame();
    for task in std::mem::take(&mut window.tasks) {
        block_on(window.finish(task));
    }
}

fn data(window: &Window, tab: TabId) -> &DataTab {
    window.app.data_tab(tab).expect("a data tab")
}

#[test]
fn the_rows_stay_where_they_are_while_they_are_sorted() {
    let (mut window, tab) = window();
    let labels = [
        "column 0",
        "column 1",
        "old value 0 0",
        "✕",
        "⟳ Refresh",
        "100 row(s)",
    ];
    let before = labels.map(|l| window.visible(l).unwrap_or_else(|| panic!("no {l}")));

    sort(&mut window, tab, 0);
    assert!(data(&window, tab).query.running);
    assert!(!window.shows(WORKING));
    assert_eq!(labels.map(|l| window.visible(l)), before.map(Some));

    // Only when it takes long there is something to tell.
    wait(&mut window, 1000);
    assert_eq!(
        labels[..3]
            .iter()
            .map(|l| window.visible(l))
            .collect::<Vec<_>>(),
        before[..3].iter().copied().map(Some).collect::<Vec<_>>()
    );
    let texts = window.texts();
    assert!(texts.iter().any(|t| t.starts_with("sorting…")), "{texts:?}");
}

#[test]
fn the_sorted_rows_come_without_an_animation() {
    let (mut window, tab) = window();
    sort(&mut window, tab, 0);
    let _ = window.app.update(answer(tab, Ok(rows("new"))));
    assert!(window.shows("new value 0 0") && !window.shows("old value 0 0"));

    let panel = window.visible("WHERE").expect("the filters");
    let log = window.visible("Log").expect("the log");
    let panel = Rectangle::new(
        panel.position(),
        Size::new(window.size.width - panel.x, log.y - panel.y - 10.0),
    );
    let at_once = window.pixels(&Theme::Light, 1.0).part(panel);
    wait(&mut window, 5000);
    let later = window.pixels(&Theme::Light, 1.0).part(panel);
    assert!(at_once == later, "nothing fades, moves or counts");
}

#[test]
fn sorting_goes_to_the_first_row_and_stays_at_the_column() {
    let (mut window, tab) = window();
    let to = AbsoluteOffset {
        x: 300.0,
        y: 1200.0,
    };
    block_on(window.finish(operation::scroll_to(grid_body_id(tab), to)));
    follow_scroll(&mut window);
    let at = data(&window, tab).query.scroll;
    assert_eq!((at.x, at.y), (300.0, 1200.0));

    sort(&mut window, tab, 5);
    assert_eq!(data(&window, tab).query.scroll.y, 1200.0, "not yet");
    let task = window.app.update(answer(tab, Ok(rows("new"))));
    block_on(window.finish(task));
    follow_scroll(&mut window);
    let at = data(&window, tab).query.scroll;
    assert_eq!((at.x, at.y), (300.0, 0.0));
    let header = window.visible("column 5").expect("the header");
    let cell = window.visible("new value 0 5").expect("the first row");
    assert_eq!(header.x, cell.x);
}

/// A row is changed by its place in the grid, and other rows are about to come.
#[test]
fn rows_do_not_change_while_they_are_sorted() {
    let (mut window, tab) = window();
    assert!(matches!(data(&window, tab).structure, Load::Ready(_)));
    let menu = || {
        Message::ShowMenuAt(
            Menu::Cell {
                tab,
                row: 0,
                col: 0,
            },
            Point::new(300.0, 300.0),
        )
    };
    let _ = window.app.update(menu());
    assert_eq!(window.app.rows_editable(tab), Ok(()));
    assert!(window.shows("Delete row"), "{:?}", window.texts());

    sort(&mut window, tab, 0);
    for action in [
        Action::EditRow(tab, 0),
        Action::DeleteRow(tab, 0),
        Action::AddRow(tab),
    ] {
        let _ = window.app.update(Message::Do(action));
    }
    assert!(window.app.row_editor.is_none() && window.app.confirm_delete.is_none());
    let _ = window.app.update(menu());
    assert!(!window.shows("Delete row"));

    let _ = window.app.update(answer(tab, Ok(rows("new"))));
    assert!(window.app.menu.is_none(), "it was about another row");
    let _ = window.app.update(Message::Do(Action::DeleteRow(tab, 0)));
    assert!(window.app.confirm_delete.is_some());
}

#[test]
fn a_sort_that_fails_says_why() {
    let (mut window, tab) = window();
    sort(&mut window, tab, 0);
    let _ = window.app.update(answer(tab, Err("too slow".into())));
    let q = &data(&window, tab).query;
    assert!(!q.running && q.results.is_empty());
    assert_eq!(q.error_text(), Some("too slow"));
}

#[test]
fn a_refresh_still_shows_that_it_runs() {
    let (mut window, tab) = window();
    let _ = window.app.update(Message::Do(Action::ReloadData(tab)));
    assert!(window.shows(WORKING));
}

/// Typed in the field above the grid, instead of a click on a header.
#[test]
fn the_rows_stay_when_another_order_is_typed() {
    let (mut window, tab) = window();
    let reload = || Message::Do(Action::ReloadData(tab));
    let _ = window.app.update(Message::OrderBy(tab, "id DESC".into()));
    let _ = window.app.update(reload());
    assert!(data(&window, tab).query.running);
    assert!(!window.shows(WORKING) && window.shows("old value 0 0"));
    let _ = window.app.update(answer(tab, Ok(rows("new"))));
    assert!(data(&window, tab).query.finished.is_none(), "no animation");

    // The same order again is a refresh.
    let _ = window.app.update(reload());
    assert!(window.shows(WORKING));
    let _ = window.app.update(answer(tab, Ok(rows("new"))));

    // With another filter or limit these are other rows.
    for other in [
        Message::Filter(tab, "id > 10".into()),
        Message::Limit(tab, "50".into()),
    ] {
        let order = format!("{} ASC", data(&window, tab).order_by);
        let _ = window.app.update(Message::OrderBy(tab, order));
        let _ = window.app.update(other);
        let _ = window.app.update(reload());
        assert!(window.shows(WORKING));
        let _ = window.app.update(answer(tab, Ok(rows("new"))));
    }

    // After a mistake there are no rows to keep.
    let _ = window.app.update(Message::OrderBy(tab, "idd".into()));
    let _ = window.app.update(reload());
    let _ = window.app.update(answer(tab, Err("no such column".into())));
    let _ = window.app.update(Message::OrderBy(tab, "id".into()));
    let _ = window.app.update(reload());
    assert!(window.shows(WORKING));
}
