//! Opening, sorting and refreshing a table, and going to another one: only what
//! has to change on the screen does.

mod window;

use std::sync::Arc;
use std::time::Duration;

use datadam::app::{
    Action, Clause, ClauseEdit, DataTab, Load, Menu, Message, TabKind, grid_body_id,
};
use datadam::worker::{Response, TabId};
use datadam_core::domain::{
    Cell, ColumnInfo, ColumnMeta, ConnectionConfig, Dialect, DriverKind, IndexInfo, ResultSet,
    TableStructure,
};
use datadam_core::testing::{failure, script};
use iced::advanced::widget::operation::scrollable::AbsoluteOffset;
use iced::widget::operation;
use iced::widget::text_editor::{self, Edit};
use iced::{Point, Rectangle, Size, Theme};
use window::{Window, app_with, wait_for};

const WORKING: &str = "Running query…";
const COLUMNS: usize = 12;
const ROWS: usize = 100;

/// A table that was opened a while ago, with animations on.
fn window() -> (Window, TabId) {
    let mut app = app_with(datadam_core::testing::ports());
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
    let _ = app.update(Message::Worker(Response::Structure(tab, Ok(structure()))));
    let _ = app.update(answer(tab, Ok(rows("old"))));
    // That was a while ago: its animation is over.
    let open = app.tabs.iter_mut().find(|t| t.id == tab);
    if let Some(TabKind::Data(d)) = open.map(|t| &mut t.kind) {
        d.query.finished = None;
    }
    (Window::new(app, (1200.0, 700.0)), tab)
}

fn structure() -> TableStructure {
    TableStructure {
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
    }
}

fn rows(value: &str) -> ResultSet {
    first_rows(value, ROWS, COLUMNS)
}

/// The same, with fewer of them.
fn first_rows(value: &str, rows: usize, columns: usize) -> ResultSet {
    let column = |i: usize| ColumnMeta {
        name: format!("column {i}"),
        type_name: "text".into(),
        origin: None,
    };
    let row = |r: usize| {
        (0..columns)
            .map(|c| Cell::Text(format!("{value} value {r} {c}")))
            .collect()
    };
    ResultSet {
        columns: (0..columns).map(column).collect(),
        rows: (0..rows).map(row).collect::<Vec<_>>().into(),
        ..ResultSet::default()
    }
}

fn answer(tab: TabId, result: Result<ResultSet, String>) -> Message {
    let sql = script(Dialect::MySql, "SELECT * FROM orders");
    Message::Worker(Response::QueryDone {
        tab,
        result: result
            .map(|rs| vec![rs].into())
            .map_err(|e| failure(&sql, e)),
        sql,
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
    window.redraw();
    for task in std::mem::take(&mut window.tasks) {
        wait_for(window.finish(task));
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
    assert!(texts.iter().any(|t| t.starts_with("loading…")), "{texts:?}");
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
    wait_for(window.finish(operation::scroll_to(grid_body_id(tab), to)));
    follow_scroll(&mut window);
    let at = data(&window, tab).query.scroll;
    assert_eq!((at.x, at.y), (300.0, 1200.0));

    sort(&mut window, tab, 5);
    assert_eq!(data(&window, tab).query.scroll.y, 1200.0, "not yet");
    let task = window.app.update(answer(tab, Ok(rows("new"))));
    wait_for(window.finish(task));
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
fn a_refresh_keeps_the_rows_and_the_place() {
    let (mut window, tab) = window();
    let to = AbsoluteOffset {
        x: 300.0,
        y: 1200.0,
    };
    wait_for(window.finish(operation::scroll_to(grid_body_id(tab), to)));
    follow_scroll(&mut window);

    let mut refresh = |rows: ResultSet| {
        let _ = window.app.update(Message::Do(Action::ReloadData(tab)));
        assert!(data(&window, tab).query.running && !window.shows(WORKING));
        let task = window.app.update(answer(tab, Ok(rows)));
        wait_for(window.finish(task));
        follow_scroll(&mut window);
        let q = &data(&window, tab).query;
        assert!(q.finished.is_none(), "no animation");
        let last = q.results[0].rows.len() - 1;
        let shown = |r: usize| format!("new value {r} 5");
        let in_view = (0..=last).filter(|r| window.visible(&shown(*r)).is_some());
        let in_view: Vec<_> = in_view.collect();
        let at = data(&window, tab).query.scroll;
        (at.x, at.y, in_view)
    };
    let (x, y, in_view) = refresh(rows("new"));
    assert_eq!((x, y), (300.0, 1200.0));
    assert!(in_view.contains(&52), "{in_view:?}");

    // Rows were deleted: the last ones are in view, or all of them.
    for left in [40, 3] {
        let (_, y, in_view) = refresh(first_rows("new", left, COLUMNS));
        assert!(y < 1200.0);
        assert!(in_view.contains(&(left - 1)), "{left}: {in_view:?}");
    }
}

fn typed(tab: TabId, clause: Clause, text: &str) -> Message {
    let paste = Edit::Paste(Arc::new(text.into()));
    Message::Clause {
        tab,
        clause,
        edit: ClauseEdit::Do(text_editor::Action::Edit(paste)),
    }
}

/// Typed in the fields above the grid, instead of a click on a header.
#[test]
fn the_rows_stay_when_something_else_is_typed() {
    let (mut window, tab) = window();
    let reload = || Message::Do(Action::ReloadData(tab));
    for typed in [
        typed(tab, Clause::OrderBy, "id DESC"),
        typed(tab, Clause::Where, "id > 10"),
        Message::Limit(tab, "50".into()),
    ] {
        let to = AbsoluteOffset { x: 0.0, y: 600.0 };
        wait_for(window.finish(operation::scroll_to(grid_body_id(tab), to)));
        follow_scroll(&mut window);
        assert_eq!(data(&window, tab).query.scroll.y, 600.0);

        let _ = window.app.update(typed);
        let _ = window.app.update(reload());
        assert!(data(&window, tab).query.running && !window.shows(WORKING));
        let task = window.app.update(answer(tab, Ok(rows("new"))));
        wait_for(window.finish(task));
        follow_scroll(&mut window);
        let q = &data(&window, tab).query;
        assert!(q.finished.is_none(), "no animation");
        assert_eq!(q.scroll.y, 0.0, "these are other rows");
    }
}

#[test]
fn without_rows_the_tab_shows_that_it_loads() {
    let (mut window, tab) = window();
    let reload = || Message::Do(Action::ReloadData(tab));
    let _ = window.app.update(reload());
    let _ = window.app.update(answer(tab, Err("no such column".into())));
    let _ = window.app.update(reload());
    wait(&mut window, 1000);
    assert!(window.shows(WORKING));
}

fn open(window: &mut Window, table: &str) -> TabId {
    let conn = window.app.tabs[0].conn;
    let open = window.app.update(Message::Do(Action::OpenData {
        conn,
        database: "shop".into(),
        table: table.into(),
    }));
    // Only what it does to the widgets: there is no server.
    drop(open);
    window.app.active_tab.unwrap()
}

#[test]
fn a_table_opens_without_a_flash() {
    let (mut window, _) = window();
    let labels = ["WHERE", "⟳ Refresh", "+ Add row"];
    let before = labels.map(|l| window.visible(l).unwrap_or_else(|| panic!("no {l}")));

    let tab = open(&mut window, "customers");
    assert!(!window.shows(WORKING), "most are there at once");
    assert_eq!(labels.map(|l| window.visible(l)), before.map(Some));

    let _ = window.app.update(answer(tab, Ok(rows("new"))));
    assert_eq!(labels.map(|l| window.visible(l)), before.map(Some));
    let _ = window
        .app
        .update(Message::Worker(Response::Structure(tab, Ok(structure()))));
    let everything = |window: &mut Window| window.pixels(&Theme::Light, 1.0);
    let log = window.visible("Log").expect("the log");
    let right = Rectangle::new(
        Point::new(log.x, 90.0),
        Size::new(window.size.width - log.x, window.size.height - 90.0),
    );
    let at_once = everything(&mut window).part(right);
    wait(&mut window, 5000);
    assert!(at_once == everything(&mut window).part(right));
    assert_eq!(labels.map(|l| window.visible(l)), before.map(Some));
}

#[test]
fn a_table_that_takes_long_to_open_shows_that() {
    let (mut window, _) = window();
    open(&mut window, "customers");
    wait(&mut window, 1000);
    assert!(window.shows(WORKING));
}

#[test]
fn every_table_is_where_it_was_when_you_come_back() {
    let (mut window, first) = window();
    let to = AbsoluteOffset {
        x: 300.0,
        y: 1200.0,
    };
    wait_for(window.finish(operation::scroll_to(grid_body_id(first), to)));
    follow_scroll(&mut window);
    let second = open(&mut window, "customers");
    let task = window.app.update(answer(second, Ok(rows("new"))));
    wait_for(window.finish(task));
    follow_scroll(&mut window);
    assert!(window.visible("new value 0 0").is_some());

    for _ in 0..2 {
        for (tab, cell, header) in [
            (first, "old value 52 5", "column 5"),
            (second, "new value 0 1", "column 1"),
        ] {
            let task = window.app.update(Message::Do(Action::ActivateTab(tab)));
            wait_for(window.finish(task));
            let cell = window.visible(cell).expect("the rows, in the first frame");
            assert_eq!(window.visible(header).expect("its header").x, cell.x);
            follow_scroll(&mut window);
        }
    }
}

#[test]
fn what_is_asked_during_a_load_happens_after_it() {
    let (mut window, tab) = window();
    // Two clicks: descending, also when the first one is not answered yet.
    sort(&mut window, tab, 1);
    sort(&mut window, tab, 1);
    let descending = "`column 1` DESC";
    assert_eq!(data(&window, tab).order_by.text(), descending);
    let _ = window.app.update(answer(tab, Ok(rows("ascending"))));
    assert!(data(&window, tab).query.running, "it loads again");
    let _ = window.app.update(answer(tab, Ok(rows("descending"))));
    assert!(!data(&window, tab).query.running, "once");
    assert!(window.shows("descending value 0 0"));

    // Such as after a row was saved. Asked twice is still one load more.
    let reload = || Message::Do(Action::ReloadData(tab));
    for _ in 0..3 {
        let _ = window.app.update(reload());
    }
    for more in [true, false] {
        let _ = window.app.update(answer(tab, Ok(rows("new"))));
        assert_eq!(data(&window, tab).query.running, more);
    }
}

#[test]
fn the_first_rows_are_there_when_all_of_them_fit() {
    let (mut window, tab) = window();
    let _ = window.app.update(Message::Do(Action::ReloadData(tab)));
    // Also in width: iced tells no place then.
    let few = first_rows("new", 40, 3);
    let _ = window.app.update(answer(tab, Ok(few)));
    let to = AbsoluteOffset { x: 0.0, y: 900.0 };
    wait_for(window.finish(operation::scroll_to(grid_body_id(tab), to)));
    follow_scroll(&mut window);
    assert!(window.visible("new value 0 0").is_none());

    window.size.height = 1600.0;
    follow_scroll(&mut window);
    for row in [0, 39] {
        let cell = format!("new value {row} 0");
        assert!(window.visible(&cell).is_some(), "{cell}");
    }
}

#[test]
fn sorting_an_sql_result_stays_at_the_column() {
    let (mut window, tab) = window();
    let conn = window.app.tab(tab).unwrap().conn;
    let _ = window.app.update(Message::Do(Action::OpenSql {
        conn,
        database: None,
        sql: "SELECT 1".into(),
    }));
    let sql = window.app.active_tab.unwrap();
    let task = window.app.update(answer(sql, Ok(rows("sql"))));
    wait_for(window.finish(task));
    let to = AbsoluteOffset { x: 300.0, y: 600.0 };
    wait_for(window.finish(operation::scroll_to(grid_body_id(sql), to)));
    follow_scroll(&mut window);
    let header = window.visible("column 5").expect("the header");

    let task = window.app.update(Message::SortColumn(sql, 5));
    wait_for(window.finish(task));
    follow_scroll(&mut window);
    let after = window.visible("column 5").expect("the header, still");
    assert_eq!(after.x, header.x);
    assert!(window.visible("sql value 0 5").is_some(), "the first row");
}
