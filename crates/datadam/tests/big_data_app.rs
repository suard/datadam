//! A lot of columns, tables, databases, results or log lines: only what is in
//! view is built, and it works as with a few.

mod window;

use datadam::app::updates::UpdateMessage;
use datadam::app::{
    Action, ActivePane, App, GridSelection, LoadedExport, Menu, Message, Node, QueryState,
    RelationsMessage, StructureView, grid_body_id,
};
use datadam::ui::connection_dialog::DialogMessage;
use datadam::ui::export_dialog::{ExportDialog, ExportMessage, Scope};
use datadam::ui::fk_peek::{FkPeek, PeekState};
use datadam::ui::row_editor::RowEditorMessage;
use datadam::ui::style;
use datadam::ui::text_width::text_width;
use datadam::worker::{Response, Results};
use datadam_core::domain::export::{Block, Format, Options};
use datadam_core::domain::{
    Cell, ColumnInfo, ColumnMeta, ColumnOrigin, ConnId, ConnectionConfig, Dialect, DriverKind,
    ForeignKey, IndexInfo, ResultSet, RowKey, ServerError, ServerInfo, Sort, TableInfo, TableKind,
    TableStructure,
};
use datadam_core::ports::Ports;
use datadam_core::testing::{FakeConnector, FakeDatabase, cells_read, script};
use datadam_core::usecase::export_all::ExportJob;
use iced::keyboard::key::Named;
use iced::widget::Id;
use iced::widget::operation::{self, AbsoluteOffset};
use iced::{Event, Point, Rectangle, Size, Task, Theme, mouse};
use iced_test::futures::futures::StreamExt;
use iced_test::runtime::{Action as Effect, task};
use iced_test::selector::Candidate;
use std::cell::RefCell;
use std::collections::BTreeSet;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;
use window::{Window, app_with, wait_for};

const ROW_HEIGHT: f32 = 24.0;
/// That of a column with a short name and short values.
const NARROW: f32 = 60.0;
const NUMBER_WIDTH: f32 = 52.0;

/// A window with an SQL tab on a connection.
fn window() -> (Window, ConnId, u64) {
    let mut app = app_with(datadam_core::testing::ports());
    app.motion.enabled = false;
    let mut c = ConnectionConfig::new(DriverKind::MySql);
    c.name = "Shop".into();
    c.password = "secret".into();
    let conn = c.id;
    app.config.upsert(c);
    let info = ServerInfo {
        version: "8.4".into(),
        flavor: DriverKind::MySql,
    };
    let _ = app.update(Message::Worker(Response::Connected(conn, Ok(info))));
    let _ = app.update(Message::Do(Action::OpenSql {
        conn,
        database: None,
        sql: "SELECT 1".into(),
    }));
    let tab = app.active_tab.unwrap();
    (Window::new(app, (1200.0, 700.0)), conn, tab)
}

/// Does all that follows from what happened, and then the same for a frame.
fn frame(window: &mut Window) {
    for _ in 0..2 {
        let tasks = std::mem::take(&mut window.tasks);
        wait_for(window.finish(Task::batch(tasks)));
        window.redraw();
    }
    let tasks = std::mem::take(&mut window.tasks);
    wait_for(window.finish(Task::batch(tasks)));
}

fn scroll_to(window: &mut Window, id: Id, x: f32, y: f32) {
    let offset = AbsoluteOffset {
        x: Some(x),
        y: Some(y),
    };
    wait_for(window.finish(operation::scroll_to(id, offset)));
    frame(window);
}

/// Turns the wheel, with the mouse where it is.
fn wheel(window: &mut Window, x: f32, y: f32) {
    let delta = mouse::ScrollDelta::Pixels { x: -x, y: -y };
    window.send(vec![Event::Mouse(mouse::Event::WheelScrolled { delta })]);
    frame(window);
}

fn at(window: &mut Window, label: &str) -> Rectangle {
    let found = window.visible(label);
    found.unwrap_or_else(|| panic!("{label} is not in view"))
}

// --- The grid -------------------------------------------------------------

fn finish(window: &mut Window, tab: u64, result: Result<Vec<ResultSet>, ServerError>) {
    use datadam_core::testing::failure;
    let sql = script(Dialect::MySql, "SELECT 1");
    let result = match result {
        Ok(sets) => Ok(sets.into()),
        Err(e) => Err(failure(&sql, e)),
    };
    let _ = window.app.update(Message::Worker(Response::QueryDone {
        tab,
        sql,
        result,
        lost_session: false,
        in_transaction: None,
        session_database: None,
    }));
}

/// Column 7 is called "n7", and has "r3c7" in row 3.
fn set(rows: usize, columns: usize) -> ResultSet {
    let column = |i| ColumnMeta {
        name: format!("n{i}"),
        type_name: "VAR_STRING".into(),
        origin: None,
    };
    let row = |r| -> Vec<Cell> {
        let cell = |c| Cell::Text(format!("r{r}c{c}"));
        (0..columns).map(cell).collect()
    };
    ResultSet {
        columns: (0..columns).map(column).collect(),
        rows: (0..rows).map(row).collect::<Vec<_>>().into(),
        ..ResultSet::default()
    }
}

/// As [`set`], with all columns as wide as each other.
fn narrow(rows: usize, columns: usize) -> ResultSet {
    let row = vec![Cell::Text("x".into()); columns];
    let mut set = set(0, columns);
    for column in &mut set.columns {
        column.name = "n".into();
    }
    set.rows = vec![row; rows].into();
    set
}

fn grid(set: ResultSet) -> (Window, u64) {
    let (mut window, _, tab) = window();
    finish(&mut window, tab, Ok(vec![set]));
    frame(&mut window);
    (window, tab)
}

fn query(app: &App, tab: u64) -> &QueryState {
    app.tab(tab).unwrap().kind.query().unwrap()
}

#[test]
fn the_grid_draws_the_same_for_any_number_of_columns() {
    let drawn = |columns: usize| {
        let (mut window, tab) = grid(narrow(100, columns));
        let places = [0.0, (columns / 2) as f32 * NARROW, 1.0e6];
        places.map(|x| {
            scroll_to(&mut window, grid_body_id(tab), x, 0.0);
            window.texts().len()
        })
    };
    assert_eq!(drawn(200), drawn(1_000));
}

#[test]
fn a_cell_far_to_the_right_is_the_one_clicked() {
    let (mut window, tab) = grid(set(50, 1_000));
    scroll_to(&mut window, grid_body_id(tab), 1.0e6, 0.0);
    let cell = at(&mut window, "r3c997").center();
    window.click_at(cell);
    let one = GridSelection {
        anchor: (3, 997),
        focus: (3, 997),
        dragging: true,
    };
    assert_eq!(query(&window.app, tab).selection, Some(one));
}

#[test]
fn the_header_stays_above_its_columns() {
    let (mut window, tab) = grid(set(50, 1_000));
    let same = |window: &mut Window, column: usize| {
        let name = at(window, &format!("n{column}"));
        let cell = at(window, &format!("r0c{column}"));
        assert!((name.x - cell.x).abs() < 0.5, "{column}: {name:?} {cell:?}");
    };
    same(&mut window, 3);
    // With the mouse over the rows, and over the header.
    for (over, column) in [("r2c3", 40), ("n40", 80), ("r2c80", 400)] {
        let mouse = at(&mut window, over).center();
        window.move_to(mouse);
        // The widths of the names n0 to n9, n10 to n99 and the rest.
        let width = |c: usize| {
            let of = |from: usize, to: usize| c.clamp(from, to) - from;
            of(0, 10) as f32 * 75.0 + of(10, 100) as f32 * 82.8 + of(100, 1_000) as f32 * 90.6
        };
        let x = query(&window.app, tab).scroll.x;
        wheel(&mut window, width(column) - x, 0.0);
        let around = column.saturating_sub(60)..(column + 60).min(1_000);
        let shown = around.filter(|c| window.visible(&format!("n{c}")).is_some());
        let shown: Vec<usize> = shown.collect();
        assert!(shown.len() > 5, "{shown:?}");
        for column in shown {
            // One at the edge can be behind the row numbers.
            if window.visible(&format!("r0c{column}")).is_some() {
                same(&mut window, column);
            }
        }
        if window.visible(&format!("n{column}")).is_none() {
            panic!("{column} is not in view");
        }
    }
}

#[test]
fn scrolling_sideways_keeps_the_row_numbers_and_the_header_in_place() {
    let (mut window, tab) = grid(set(50, 1_000));
    let sign = at(&mut window, "#");
    let header = at(&mut window, "n0").y;
    let numbers = Rectangle::new(
        Point::new(sign.center_x() - NUMBER_WIDTH / 2.0, sign.y),
        // Without the line at the right, that is there while scrolled.
        Size::new(NUMBER_WIDTH - 2.0, 6.0 * ROW_HEIGHT),
    );
    let before = window.pixels(&Theme::Dark, 1.0).part(numbers);
    scroll_to(&mut window, grid_body_id(tab), 1.0e6, 0.0);
    let after = window.pixels(&Theme::Dark, 1.0).part(numbers);
    assert!(before == after, "the row numbers");
    assert_eq!(at(&mut window, "n997").y, header);

    window.sent.clear();
    let second = Point::new(sign.center_x(), sign.center_y() + 2.0 * ROW_HEIGHT);
    window.click_at(second);
    let row = |m: &Message| matches!(m, Message::RowPress { row: 1, .. });
    assert!(window.sent.iter().any(row), "{:?}", window.sent);
}

#[test]
fn sorting_a_column_far_to_the_right_sorts_that_one() {
    let (mut window, tab) = grid(set(9, 1_000));
    scroll_to(&mut window, grid_body_id(tab), 1.0e6, 0.0);
    // Ascending, and then descending.
    for (first, descending) in [("r0c997", false), ("r8c997", true)] {
        let name = at(&mut window, "n997").center();
        window.click_at(name);
        frame(&mut window);
        let sort = Sort {
            column: 997,
            descending,
        };
        assert_eq!(query(&window.app, tab).sort, Some(sort));
        // In the first row, and the grid is still at that column.
        let row = at(&mut window, first).y - at(&mut window, "n997").y;
        assert!((row - ROW_HEIGHT).abs() < 2.0, "{row}");
    }
}

#[test]
fn an_arrow_reaches_a_column_far_to_the_right() {
    let (mut window, tab) = grid(set(9, 1_000));
    let first = at(&mut window, "r0c0").center();
    window.click_at(first);
    wait_for(window.update(Message::MouseReleased));
    let key = |key| Message::NavKey { key, shift: false };
    wait_for(window.update(Message::PaneClicked(datadam::app::ActivePane::Grid)));
    for column in 1..=60 {
        wait_for(window.update(key(Named::ArrowRight)));
        let cell = at(&mut window, &format!("r0c{column}"));
        assert!(cell.width > 20.0, "{column}: {cell:?}");
    }
    assert_eq!(query(&window.app, tab).selection.unwrap().focus, (0, 60));
    frame(&mut window);
    let (name, cell) = (at(&mut window, "n60"), at(&mut window, "r0c60"));
    assert!((name.x - cell.x).abs() < 0.5);
}

/// The mouse stays where it is while the grid moves under it, by as much as the
/// columns or rows that are built do.
#[test]
fn a_drag_goes_on_past_what_is_in_view() {
    for (x, y) in [(NARROW, 0.0), (0.0, ROW_HEIGHT)] {
        let (mut window, tab) = grid(narrow(200, 200));
        let cell = window.visible_all("x")[0].center();
        // Past the columns and rows that are built outside the view.
        window.move_to(cell + iced::Vector::new(5.0 * NARROW, 0.0));
        let press = mouse::Event::ButtonPressed(mouse::Button::Left);
        window.send(vec![Event::Mouse(press)]);
        let from = query(&window.app, tab).selection.unwrap().anchor;
        for step in 1..=30 {
            wheel(&mut window, x, y);
            let selection = query(&window.app, tab).selection.unwrap();
            let wanted = if x > 0.0 {
                (from.0, from.1 + step)
            } else {
                (from.0 + step, from.1)
            };
            assert_eq!(selection.focus, wanted, "{step}");
            assert_eq!(selection.anchor, from);
        }
    }
}

#[test]
fn a_tooltip_does_not_go_to_another_column() {
    let long = "a long value that does not fit in a column of 360 wide, not at all";
    let mut wide = narrow(30, 200);
    let mut row = vec![Cell::Text("x".into()); 200];
    row[6] = Cell::Text(long.into());
    // The width of a column goes by its first 200 rows.
    let mut rows = vec![vec![Cell::Text("x".into()); 200]; 220];
    rows[210] = row;
    wide.rows = rows.into();
    let (mut window, tab) = grid(wide);
    scroll_to(&mut window, grid_body_id(tab), 0.0, 205.0 * ROW_HEIGHT);
    let cell = window.visible_start(&long[..10]).expect("the value");
    // The rows, without the scrollbars: those look at the mouse as well.
    let rows = Rectangle::new(Point::new(350.0, 420.0), Size::new(800.0, 145.0));
    let away = Point::new(5.0, 5.0);
    let look = |window: &mut Window, mouse: Point| {
        window.move_to(mouse);
        frame(window);
        window.pixels(&Theme::Dark, 1.0).part(rows)
    };
    let closed = look(&mut window, away);
    let mouse = cell.center();
    assert!(look(&mut window, mouse) != closed, "there is a tooltip");
    // To the next column, which has nothing to tell.
    wheel(&mut window, NARROW, 0.0);
    let moved = window.pixels(&Theme::Dark, 1.0).part(rows);
    assert!(moved == look(&mut window, away), "and then not");
    // And back.
    window.move_to(mouse);
    wheel(&mut window, -NARROW, 0.0);
    assert!(look(&mut window, mouse) != closed, "there it is again");
}

#[test]
fn many_results_show_a_few_buttons() {
    let buttons = |window: &Window| {
        let texts = window.texts();
        let shown = |t: &&String| t.starts_with("Result ") || *t == "…";
        texts.iter().filter(shown).cloned().collect::<Vec<_>>()
    };
    let results = |from: usize, to: usize| (from..=to).map(|i| format!("Result {i}"));
    let dots = || std::iter::once("…".to_string());

    let (mut window, _, tab) = window();
    finish(&mut window, tab, Ok(vec![set(1, 1); 20]));
    assert!(buttons(&window).into_iter().eq(results(1, 20)));

    finish(&mut window, tab, Ok(vec![set(1, 1); 10_000]));
    assert!(
        buttons(&window)
            .into_iter()
            .eq(results(1, 11).chain(dots()))
    );
    window.click("Result 11");
    assert_eq!(query(&window.app, tab).selected, 10);
    assert!(
        buttons(&window)
            .into_iter()
            .eq(results(1, 21).chain(dots()))
    );
    wait_for(window.update(Message::SelectResult(tab, 11)));
    let around = dots().chain(results(2, 22)).chain(dots());
    assert!(buttons(&window).into_iter().eq(around));
    wait_for(window.update(Message::SelectResult(tab, 9_999)));
    let last = dots().chain(results(9_990, 10_000));
    assert!(buttons(&window).into_iter().eq(last));
}

/// The list above an SQL editor follows the databases of its connection.
#[test]
fn a_database_can_be_chosen_from_the_list() {
    let (mut window, conn, tab) = window();
    let label = at(&mut window, "Database:");
    let list = Point::new(label.x + label.width + 60.0, label.center_y());
    let pick = |window: &mut Window, line: usize| {
        window.click_at(list);
        frame(window);
        // The lines are below the list, which is 32 high.
        let line = 32.0 + line as f32 * 28.0;
        window.click_at(list + iced::Vector::new(0.0, line));
        frame(window);
        let tab = &window.app.tab(tab).unwrap().kind;
        let datadam::app::TabKind::Sql(sql) = tab else {
            panic!("an SQL tab");
        };
        sql.database.clone()
    };
    for names in [vec!["a", "b"], vec!["c", "d", "e"]] {
        let all = names.iter().map(|n| n.to_string()).collect();
        let _ = (window.app).update(Message::Worker(Response::Databases(conn, Ok(all))));
        for (i, name) in names.iter().enumerate() {
            assert_eq!(pick(&mut window, i + 1).as_deref(), Some(*name));
        }
        assert_eq!(pick(&mut window, 0), None);
    }
}

/// What is past the edge of a cell takes as long to lay out as what is seen.
#[test]
fn a_long_value_is_there_as_far_as_it_can_be_seen() {
    for mono in [false, true] {
        for part in ["x", "i", "some words ", "日本", "é"] {
            let value = part.repeat(5_000);
            let mut set = narrow(3, 2);
            set.rows = vec![vec![Cell::Text(value.clone()); 2]; 3].into();
            let (mut window, _, tab) = window();
            window.app.mono_grid = mono;
            finish(&mut window, tab, Ok(vec![set]));
            frame(&mut window);
            let shown = window.texts();
            let shown = shown.iter().find(|t| t.starts_with(part)).unwrap();
            // At least up to the edge, for a column of 360 wide.
            let font = if mono { style::MONO } else { style::SANS };
            let wide = text_width(shown, 14.0, font);
            assert!((354.0..520.0).contains(&wide), "{part} {mono}: {wide}");
        }
    }
}

/// A window with the rows of the table orders. Column 0 is the key, and `link`
/// refers to another table.
fn data(mut set: ResultSet, link: &str) -> (Window, u64) {
    let (mut window, conn, _) = window();
    let _ = window.app.update(Message::Do(Action::OpenData {
        conn,
        database: "shop".into(),
        table: "orders".into(),
    }));
    let tab = window.app.active_tab.unwrap();
    for column in &mut set.columns {
        column.origin = Some(ColumnOrigin {
            database: "shop".into(),
            table: "orders".into(),
            column: column.name.clone(),
        });
    }
    finish(&mut window, tab, Ok(vec![set]));
    let key = IndexInfo {
        name: "PRIMARY".into(),
        columns: vec!["n0".into()],
        unique: true,
        primary: true,
        index_type: "BTREE".into(),
    };
    let column = ColumnInfo {
        name: "n0".into(),
        column_type: "varchar(20)".into(),
        key: "PRI".into(),
        nullable: false,
        default: None,
        extra: String::new(),
        comment: String::new(),
    };
    let structure = TableStructure {
        columns: vec![column],
        indexes: vec![key],
        ddl: String::new(),
    };
    let structure = Response::Structure(tab, Ok(structure));
    let _ = window.app.update(Message::Worker(structure));
    let round = window.app.conns[&conn].round;
    let key = ForeignKey {
        name: "fk".into(),
        table: "orders".into(),
        columns: vec![link.into()],
        ref_database: "shop".into(),
        ref_table: "customer".into(),
        ref_columns: vec!["id".into()],
    };
    let _ = window.app.update(Message::Worker(Response::ForeignKeys {
        conn,
        round,
        database: "shop".into(),
        result: Ok(vec![key]),
    }));
    frame(&mut window);
    (window, tab)
}

/// Everything that can be done with a cell, in one of the last columns.
#[test]
fn a_cell_far_to_the_right_has_its_link_its_menu_and_its_editor() {
    let (mut window, tab) = data(set(50, 1_000), "n996");
    scroll_to(&mut window, grid_body_id(tab), 1.0e6, 0.0);
    // One column has the link, and all of its rows.
    let links = window.visible_all("↗");
    let cell = at(&mut window, "r3c996");
    let next = at(&mut window, "r3c997");
    assert!(links.iter().all(|l| l.x > cell.x && l.x < next.x));

    let sent = |window: &mut Window, wanted: fn(&Message) -> Option<(u64, usize, usize)>| {
        let found = window.sent.iter().filter_map(wanted).collect::<Vec<_>>();
        window.sent.clear();
        found
    };
    window.move_to(next.center());
    window.sent.clear();
    let press = mouse::Event::ButtonPressed(mouse::Button::Right);
    window.send(vec![Event::Mouse(press)]);
    let menus = sent(&mut window, |m| match m {
        Message::ShowMenu(Menu::Cell { tab, row, col }) => Some((*tab, *row, *col)),
        _ => None,
    });
    assert_eq!(menus, [(tab, 3, 997)]);
    wait_for(window.update(Message::CloseMenu));

    let link = links.iter().find(|l| (l.y - cell.y).abs() < 6.0);
    window.click_at(link.expect("a link in that row").center());
    let peeks = sent(&mut window, |m| match m {
        Message::PeekCell { tab, row, col } => Some((*tab, *row, *col)),
        _ => None,
    });
    assert_eq!(peeks, [(tab, 3, 996)]);
    let peek = window.app.fk_peek.take().expect("the row it refers to");
    assert_eq!(peek.stack[0].table, "customer");

    window.click_at(next.center());
    window.send(iced_test::simulator::click().collect());
    let edits = sent(&mut window, |m| match m {
        Message::Do(Action::EditRow(tab, row)) => Some((*tab, *row, 0)),
        _ => None,
    });
    assert_eq!(edits, [(tab, 3, 0)]);
}

/// The place that the app builds around is the one that is drawn, whatever
/// happens to the size.
#[test]
fn the_grid_is_never_empty_after_another_size() {
    let (mut window, tab) = grid(set(1_000, 200));
    let over = at(&mut window, "r2c3").center();
    window.move_to(over);
    for (x, y) in [(1.0e6, 1.0e6), (-900.0, -900.0)] {
        wheel(&mut window, x, y);
        for size in [(2_400.0, 1_400.0), (800.0, 500.0), (1_200.0, 700.0)] {
            window.size = size.into();
            frame(&mut window);
            let scroll = query(&window.app, tab).scroll;
            let last = scroll.x > 1_000.0 && scroll.y > 1_000.0;
            assert!(last, "{scroll:?}");
            let cells = window.select(|c| match c {
                iced_test::selector::Candidate::Text {
                    content,
                    visible_bounds,
                    ..
                } if content.starts_with('r') && content.contains('c') => visible_bounds,
                _ => None,
            });
            let seen = cells.iter().filter(|b| b.height > 12.0).count();
            assert!(seen > 10, "{size:?}: {seen}");
        }
    }
}

// --- The navigator ----------------------------------------------------------

fn table(name: String) -> TableInfo {
    TableInfo {
        name,
        kind: TableKind::Table,
        engine: None,
        rows_estimate: None,
        comment: String::new(),
    }
}

fn navigator_id() -> Id {
    Id::from("navigator-scroll")
}

/// The navigator with the databases `names` of a connection.
fn databases(names: Vec<String>) -> (Window, ConnId) {
    let (mut window, conn, _) = window();
    let app = &mut window.app;
    let _ = app.update(Message::Toggle(Node::Conn(conn)));
    let _ = app.update(Message::Worker(Response::Databases(conn, Ok(names))));
    frame(&mut window);
    (window, conn)
}

/// Opens a database, with tables from "t0" on.
fn open(window: &mut Window, conn: ConnId, database: &str, tables: Result<usize, &str>) {
    let node = Node::Db(conn, database.into());
    let _ = window.app.update(Message::Toggle(node));
    let tables = match tables {
        Ok(count) => Ok((0..count).map(|i| table(format!("t{i}"))).collect()),
        Err(e) => Err(e.to_string()),
    };
    let answer = Response::Tables(conn, database.into(), tables);
    let _ = window.app.update(Message::Worker(answer));
    frame(window);
}

fn table_node(conn: ConnId, name: &str) -> Node {
    Node::Table(conn, "a".into(), name.into())
}

/// How many texts there are at the top, halfway and at the end of `lines` lines.
fn drawn(window: &mut Window, lines: usize) -> [usize; 3] {
    let places = [0.0, (lines / 2) as f32 * ROW_HEIGHT, 1.0e6];
    places.map(|y| {
        scroll_to(window, navigator_id(), 0.0, y);
        window.texts().len()
    })
}

#[test]
fn the_navigator_draws_the_same_for_any_number_of_tables() {
    let tables = |count| {
        let (mut window, conn) = databases(vec!["a".into()]);
        open(&mut window, conn, "a", Ok(count));
        drawn(&mut window, count)
    };
    assert_eq!(tables(100), tables(10_000));
    let names = |count| {
        let names = (0..count).map(|i| format!("d{i}")).collect();
        drawn(&mut databases(names).0, count)
    };
    assert_eq!(names(100), names(10_000));
}

fn press(window: &mut Window, key: Named) {
    wait_for(window.update(Message::NavKey { key, shift: false }));
}

#[test]
fn an_arrow_reaches_the_last_table() {
    let (mut window, conn) = databases(vec!["a".into(), "b".into()]);
    open(&mut window, conn, "a", Ok(10_000));
    let log = at(&mut window, "Database Navigator");
    window.app.selected = Some(table_node(conn, "t9997"));
    for name in ["t9998", "t9999", "b", "b"] {
        press(&mut window, Named::ArrowDown);
        let line = at(&mut window, name);
        assert!(
            line.height > 12.0 && line.y > log.y + log.height,
            "{line:?}"
        );
    }
    assert_eq!(window.app.selected, Some(Node::Db(conn, "b".into())));
    press(&mut window, Named::ArrowUp);
    assert_eq!(window.app.selected, Some(table_node(conn, "t9999")));
    // Its database is far above it.
    press(&mut window, Named::ArrowLeft);
    assert_eq!(window.app.selected, Some(Node::Db(conn, "a".into())));
    assert!(at(&mut window, "a").height > 12.0);
    // It stays in view when its tables go and come back.
    press(&mut window, Named::ArrowLeft);
    assert!(window.visible("b").is_some());
    press(&mut window, Named::ArrowRight);
    assert!(window.visible("a").is_some() && window.visible("t0").is_some());
}

#[test]
fn an_error_above_the_tables_is_shown_in_full() {
    let error = "Access denied for user 'reader'@'%' to database 'a', \
                 ask_the_owner_of_this_database_with_a_very_long_name_for_it to give you rights";
    let (mut window, conn) = databases(vec!["b".into(), "a".into(), "c".into()]);
    open(&mut window, conn, "b", Err(error));
    open(&mut window, conn, "a", Ok(10_000));
    let (above, text, below) = (
        at(&mut window, "b"),
        at(&mut window, error),
        at(&mut window, "a"),
    );
    assert!(text.height > 3.0 * 15.0, "on some lines: {text:?}");
    // Not over the lines around it, and with no gap.
    let before = text.y - (above.y + above.height);
    let after = below.y - (text.y + text.height);
    assert!((0.0..8.0).contains(&before), "{before}");
    assert!((0.0..8.0).contains(&after), "{after}");

    // The place of what is below it is right too.
    window.app.selected = Some(table_node(conn, "t9998"));
    for (key, name) in [(Named::ArrowDown, "t9999"), (Named::ArrowDown, "c")] {
        press(&mut window, key);
        assert!(at(&mut window, name).height > 12.0, "{name}");
    }
    frame(&mut window);
    let last = at(&mut window, "c");
    scroll_to(&mut window, navigator_id(), 0.0, 1.0e6);
    let room = last.y - at(&mut window, "c").y;
    assert!((0.0..12.0).contains(&room), "below the last line: {room}");
}

#[test]
fn a_click_after_scrolling_selects_that_table() {
    let (mut window, conn) = databases(vec!["a".into()]);
    open(&mut window, conn, "a", Ok(10_000));
    let over = at(&mut window, "t3").center();
    window.move_to(over);
    wheel(&mut window, 0.0, 5_000.0 * ROW_HEIGHT);
    let table = at(&mut window, "t5005").center();
    window.click_at(table);
    assert_eq!(window.app.selected, Some(table_node(conn, "t5005")));
}

/// The first click is on another line than the second: together they are no
/// double click.
#[test]
fn two_clicks_on_different_tables_open_none() {
    let (mut window, conn) = databases(vec!["a".into()]);
    open(&mut window, conn, "a", Ok(300));
    let over = at(&mut window, "t3").center();
    window.move_to(over);
    // Where the lines above the view are all built.
    wheel(&mut window, 0.0, 100.0 * ROW_HEIGHT);
    let tabs = window.app.tabs.len();
    window.send(iced_test::simulator::click().collect());
    wheel(&mut window, 0.0, ROW_HEIGHT);
    window.send(iced_test::simulator::click().collect());
    assert_eq!(window.app.tabs.len(), tabs);
    window.send(iced_test::simulator::click().collect());
    assert_eq!(window.app.tabs.len(), tabs + 1, "on the same one it does");
}

/// The scrollable remembers where it was while there are fewer lines.
#[test]
fn tables_that_come_back_are_drawn_at_once() {
    let (mut window, conn) = databases(vec!["a".into()]);
    open(&mut window, conn, "a", Ok(10_000));
    scroll_to(&mut window, navigator_id(), 0.0, 5_000.0 * ROW_HEIGHT);
    let node = || Message::Toggle(Node::Db(conn, "a".into()));
    let before = at(&mut window, "t5005");
    wait_for(window.update(node()));
    assert!(window.visible("a").is_some());
    for _ in 0..2 {
        frame(&mut window);
    }
    wait_for(window.update(node()));
    assert_eq!(at(&mut window, "t5005"), before);
}

/// The tables in view: "t" and a number.
fn tables_in_view(window: &mut Window) -> usize {
    let found = window.select(|c| match c {
        iced_test::selector::Candidate::Text {
            content,
            visible_bounds,
            ..
        } if content.starts_with('t') && content[1..].parse::<u32>().is_ok() => visible_bounds,
        _ => None,
    });
    found.iter().filter(|b| b.height > 12.0).count()
}

/// Without connections the scrollable goes, and with it where it was.
#[test]
fn the_tables_of_another_connection_start_at_the_top() {
    let (mut window, conn) = databases(vec!["a".into()]);
    open(&mut window, conn, "a", Ok(10_000));
    scroll_to(&mut window, navigator_id(), 0.0, 3_000.0 * ROW_HEIGHT);
    assert!(tables_in_view(&mut window) > 10);
    window.app.config.remove(conn);
    window.app.conns.clear();
    window.app.expanded.clear();
    frame(&mut window);

    let mut c = ConnectionConfig::new(DriverKind::MySql);
    c.password = "secret".into();
    let other = c.id;
    window.app.config.upsert(c);
    let info = ServerInfo {
        version: "8.4".into(),
        flavor: DriverKind::MySql,
    };
    let _ = window.app.update(Message::Toggle(Node::Conn(other)));
    let connected = Response::Connected(other, Ok(info));
    let _ = window.app.update(Message::Worker(connected));
    let names = Response::Databases(other, Ok(vec!["a".into()]));
    let _ = window.app.update(Message::Worker(names));
    open(&mut window, other, "a", Ok(5_000));
    assert!(window.visible("t0").is_some());
    assert!(tables_in_view(&mut window) > 10);
}

/// One table less, and the wheel before the next frame.
#[test]
fn scrolling_right_after_a_table_went_shows_tables() {
    for up in [2_400.0, 24.0, -2_400.0, 1.0e6, -1.0e6] {
        for count in [9_999, 3_010, 100] {
            let (mut window, conn) = databases(vec!["a".into()]);
            open(&mut window, conn, "a", Ok(10_000));
            let over = at(&mut window, "t3").center();
            scroll_to(&mut window, navigator_id(), 0.0, 3_000.0 * ROW_HEIGHT);
            window.move_to(over);
            let tables = (0..count).map(|i| table(format!("t{i}"))).collect();
            let answer = Response::Tables(conn, "a".into(), Ok(tables));
            let _ = window.app.update(Message::Worker(answer));
            wheel(&mut window, 0.0, -up);
            let seen = tables_in_view(&mut window);
            assert!(seen > 10, "{count} tables, {up} up: {seen}");
            // And with more again.
            let tables = (0..10_000).map(|i| table(format!("t{i}"))).collect();
            let answer = Response::Tables(conn, "a".into(), Ok(tables));
            let _ = window.app.update(Message::Worker(answer));
            frame(&mut window);
            let seen = tables_in_view(&mut window);
            assert!(seen > 10, "{count} tables, {up} up, and back: {seen}");
        }
    }
}

// --- The log ----------------------------------------------------------------

fn fails(window: &mut Window, tab: u64, message: &str) {
    finish(window, tab, Err(ServerError::from(message)));
    window.app.toasts.clear();
}

/// The place of a line of the log in which this is.
fn logged(window: &Window, text: &str) -> String {
    let line = window.app.log.iter().rev().find(|l| l.contains(text));
    line.unwrap_or_else(|| panic!("{text} is not in the log"))
        .clone()
}

#[test]
fn a_long_line_in_the_log_is_cut() {
    let (mut window, _, tab) = window();
    fails(&mut window, tab, &"é".repeat(10_000));
    let line = window.app.log.last().unwrap();
    let (start, rest) = line.split_once('…').expect("it was cut");
    assert_eq!(start.chars().count(), 2_000);
    let all = 10_000 + start.chars().filter(|c| *c != 'é').count();
    assert_eq!(rest, format!(" ({}{} characters)", "10,0", all - 10_000));
    // All of the error is still there.
    assert_eq!(
        query(&window.app, tab)
            .error_text()
            .unwrap()
            .chars()
            .count(),
        10_000
    );

    fails(&mut window, tab, "short");
    assert!(logged(&window, "short").ends_with("Error: short"));
}

#[test]
fn the_log_draws_the_same_for_any_number_of_lines() {
    let texts = |lines: usize| {
        let (mut window, _, tab) = window();
        for i in 0..lines {
            fails(&mut window, tab, &format!("line {i}"));
        }
        window.texts().len()
    };
    assert_eq!(texts(50), texts(500));
    // And it keeps no more than that.
    assert_eq!(texts(500), texts(510));
}

#[test]
fn the_log_stays_at_the_newest_line() {
    let (mut window, _, tab) = window();
    let long = "a word and ".repeat(60);
    for i in 0..60 {
        fails(&mut window, tab, &format!("{i} {long}end of {i}"));
        frame(&mut window);
    }
    let pane = |window: &mut Window| {
        let log = at(window, "Log");
        Rectangle::new(
            Point::new(log.x, log.y + log.height),
            Size::new(800.0, window.size.height - log.y - log.height),
        )
    };
    let area = pane(&mut window);
    // The last row of the newest line is at the bottom.
    let end = |window: &mut Window, i: usize| {
        let wanted = format!("end of {i}");
        let rows = window.select(move |c| match c {
            iced_test::selector::Candidate::Text {
                content,
                visible_bounds,
                ..
            } if content.contains("word") && content.ends_with(&wanted) => visible_bounds,
            _ => None,
        });
        // The error is above the log too.
        rows.into_iter().find(|r| r.y >= area.y)
    };
    let bottom = |r: Rectangle| r.y + r.height;
    let newest = end(&mut window, 59).expect("the newest line");
    assert!(window.size.height - bottom(newest) < 10.0, "{newest:?}");
    assert!(newest.height > 40.0, "on more than one row: {newest:?}");

    // Scrolled up, it goes on showing older lines.
    window.move_to(area.center());
    wheel(&mut window, 0.0, -2_000.0);
    assert!(end(&mut window, 59).is_none());
    let seen = |window: &mut Window| (0..70).filter(|i| end(window, *i).is_some()).count();
    assert!(seen(&mut window) > 0, "there are lines in view");
    fails(&mut window, tab, &format!("{long}end of 60"));
    frame(&mut window);
    assert!(end(&mut window, 60).is_none());
    assert!(seen(&mut window) > 0);

    // And back at the end it follows again.
    wheel(&mut window, 0.0, 1.0e6);
    assert!(end(&mut window, 60).is_some());
    fails(&mut window, tab, &format!("{long}end of 61"));
    frame(&mut window);
    assert!(end(&mut window, 61).is_some());
}

/// The oldest line is at the top, and all of it.
#[test]
fn the_log_can_be_read_from_its_start() {
    let (mut window, _, tab) = window();
    for i in 0..60 {
        fails(
            &mut window,
            tab,
            &format!("{i} {}", "wide words ".repeat(50)),
        );
    }
    frame(&mut window);
    let log = at(&mut window, "Log");
    window.move_to(Point::new(log.x + 100.0, log.y + 60.0));
    wheel(&mut window, 0.0, -1.0e6);
    let first = window.app.log[0].clone();
    let line = at(&mut window, &first);
    let gap = line.y - (log.y + log.height);
    assert!((0.0..10.0).contains(&gap), "{gap}");
}

/// Scrolled up, in a window that gets wider and narrower: the lines take fewer
/// rows and then more again.
#[test]
fn the_log_is_never_empty_after_a_new_width() {
    let (mut window, _, tab) = window();
    for i in 0..60 {
        fails(&mut window, tab, &format!("{i} {}", "words ".repeat(300)));
    }
    frame(&mut window);
    let log = at(&mut window, "Log");
    window.move_to(Point::new(log.x + 100.0, log.y + 60.0));
    for up in [2_000.0, 1.0e6] {
        wheel(&mut window, 0.0, -up);
        for width in [2_400.0, 800.0, 3_000.0, 1_200.0] {
            window.size.width = width;
            frame(&mut window);
            let lines = window.select(move |c| match c {
                iced_test::selector::Candidate::Text {
                    content,
                    visible_bounds,
                    ..
                } if content.contains("words") => visible_bounds,
                _ => None,
            });
            let high: f32 = lines.iter().filter(|b| b.y > log.y).map(|b| b.height).sum();
            assert!(high > 50.0, "{width}: {high}");
        }
    }
}

// --- The Structure tab and the window with a row -----------------------------

/// Column 7 is called "n7". Its comment has two lines, as that of every tenth.
fn structure(columns: usize) -> TableStructure {
    let column = |i: usize| ColumnInfo {
        name: format!("n{i}"),
        column_type: "int".into(),
        nullable: true,
        key: String::new(),
        default: None,
        extra: String::new(),
        comment: if i % 10 == 7 { "one\ntwo" } else { "one" }.into(),
    };
    TableStructure {
        columns: (0..columns).map(column).collect(),
        indexes: Vec::new(),
        ddl: "CREATE TABLE orders".into(),
    }
}

fn open_structure(window: &mut Window, conn: ConnId, table: &str, columns: usize) -> u64 {
    let _ = window.app.update(Message::Do(Action::OpenStructure {
        conn,
        database: "shop".into(),
        table: table.into(),
    }));
    let tab = window.app.active_tab.unwrap();
    let answer = Response::Structure(tab, Ok(structure(columns)));
    let _ = window.app.update(Message::Worker(answer));
    frame(window);
    tab
}

/// The places of the names that are in view, which have none missing between them.
fn names_in_view(window: &mut Window) -> Vec<(usize, Rectangle)> {
    let mut names: Vec<(usize, Rectangle)> = Vec::new();
    window.select(|candidate: Candidate<'_>| {
        if let Candidate::Text {
            content,
            visible_bounds: Some(place),
            ..
        } = candidate
            && let Some(i) = content.strip_prefix('n').and_then(|n| n.parse().ok())
        {
            names.push((i, place));
        }
        None
    });
    assert!(names.len() > 10, "{names:?}");
    let next = |pair: &[(usize, Rectangle)]| pair[0].0 + 1 == pair[1].0;
    assert!(names.windows(2).all(next), "{names:?}");
    names
}

#[test]
fn the_structure_tab_draws_the_same_for_any_number_of_columns() {
    let drawn = |columns: usize| {
        let (mut window, conn, _) = window();
        open_structure(&mut window, conn, "orders", columns);
        window.move_to(Point::new(600.0, 300.0));
        [0.0, 1_000.0, 1.0e6].map(|y| {
            wheel(&mut window, 0.0, y);
            window.texts().len()
        })
    };
    assert_eq!(drawn(200), drawn(1_000));
}

#[test]
fn the_structure_tab_scrolls_through_all_columns() {
    let (mut window, conn, _) = window();
    open_structure(&mut window, conn, "orders", 1_000);
    window.move_to(Point::new(600.0, 300.0));
    let top = at(&mut window, "Column").y;
    assert_eq!(names_in_view(&mut window)[0].0, 0);
    let mut before = names_in_view(&mut window);
    for y in [100.0, 20.0, 130.0, -50.0, 5_000.0, 9_000.0, -300.0] {
        wheel(&mut window, 0.0, y);
        let now = names_in_view(&mut window);
        // What was in view before moved by as much as the wheel.
        for (i, place) in &before {
            if let Some((_, then)) = now.iter().find(|(j, _)| i == j) {
                let cut = place.y.min(then.y) < top + 5.0;
                assert!((place.y - y - then.y).abs() < 1.5 || cut, "{y} {i}");
            }
        }
        // They reach from the top to the end of the list.
        let (first, last) = (now[0].1, now[now.len() - 1].1);
        assert!(
            first.y < top + 60.0 && last.y > 540.0,
            "{y}: {first:?} {last:?}"
        );
        before = now;
    }
    wheel(&mut window, 0.0, 1.0e6);
    assert_eq!(names_in_view(&mut window).last().unwrap().0, 999);
    wheel(&mut window, 0.0, -1.0e6);
    assert_eq!(names_in_view(&mut window)[0].0, 0);
    assert_eq!(at(&mut window, "Column").y, top);
}

/// Each of these is one end of a line, as for iced.
#[test]
fn the_structure_tab_reaches_its_end_with_any_line_ending() {
    for ending in ["\n", "\r", "\r\n", "\n\r"] {
        let (mut window, conn, _) = window();
        let mut structure = structure(300);
        for column in &mut structure.columns {
            // "one\ntwo" in every tenth.
            column.comment = column.comment.replace('\n', ending);
        }
        let tab = open_structure(&mut window, conn, "orders", 1);
        let answer = Response::Structure(tab, Ok(structure));
        window.tell(Message::Worker(answer));
        frame(&mut window);
        window.move_to(Point::new(600.0, 300.0));
        wheel(&mut window, 0.0, 1.0e6);
        let names = names_in_view(&mut window);
        let (last, place) = names[names.len() - 1];
        assert_eq!(last, 299, "{ending:?}");
        assert!(place.y > 520.0, "{ending:?}: {place:?}");
    }
}

/// The list can start in the middle: iced keeps how far the last one was scrolled.
#[test]
fn the_structure_of_another_table_is_never_empty() {
    let (mut window, conn, _) = window();
    let first = open_structure(&mut window, conn, "orders", 1_000);
    let second = open_structure(&mut window, conn, "customers", 500);
    window.move_to(Point::new(600.0, 300.0));
    wheel(&mut window, 0.0, 9_000.0);
    names_in_view(&mut window);
    for tab in [first, second, first] {
        window.tell(Message::Do(Action::ActivateTab(tab)));
        frame(&mut window);
        names_in_view(&mut window);
        for view in [StructureView::Ddl, StructureView::Columns] {
            window.tell(Message::StructureView(tab, view));
            frame(&mut window);
        }
        names_in_view(&mut window);
        wheel(&mut window, 0.0, 4_000.0);
    }
}

/// The window with a row of "n7" and "value 7" for column 7.
fn peek(columns: usize) -> Window {
    let (mut window, conn, _) = window();
    let key = RowKey(vec![("id".into(), "7".into())]);
    let mouse = Point::new(300.0, 100.0);
    let (peek, id) = FkPeek::open(conn, mouse, "shop".into(), "orders".into(), key);
    window.app.fk_peek = Some(peek);
    let cells = (0..columns).map(|i| Cell::Text(format!("value {i}")));
    let row = (set(0, columns).columns, cells.collect());
    let _ = window
        .app
        .update(Message::Worker(Response::Referenced(id, Ok(Some(row)))));
    frame(&mut window);
    window.move_to(Point::new(500.0, 300.0));
    window
}

#[test]
fn the_window_with_a_row_draws_the_same_for_any_number_of_columns() {
    let drawn = |columns: usize| {
        let mut window = peek(columns);
        [0.0, 1_000.0, 1.0e6].map(|y| {
            wheel(&mut window, 0.0, y);
            window.texts().len()
        })
    };
    assert_eq!(drawn(200), drawn(1_000));
}

#[test]
fn the_window_with_a_row_scrolls_through_all_columns() {
    let mut window = peek(1_000);
    for (y, first) in [(0.0, 0), (240.0, 9), (12_000.0, 500)] {
        wheel(&mut window, 0.0, y);
        let names = names_in_view(&mut window);
        assert!(names[0].0.abs_diff(first) < 15, "{y}: {names:?}");
        for (i, name) in names {
            let value = at(&mut window, &format!("value {i}"));
            assert!((name.center_y() - value.center_y()).abs() < 1.0, "{i}");
        }
    }
    wheel(&mut window, 0.0, 1.0e6);
    assert_eq!(names_in_view(&mut window).last().unwrap().0, 999);
}

// --- The panes of an SQL tab --------------------------------------------------

/// iced makes the widgets of new panes twice, and then lays out all of a grid again.
#[test]
fn a_grid_is_laid_out_once_when_its_tab_comes_into_view() {
    let (mut window, conn, tab) = window();
    finish(&mut window, tab, Ok(vec![set(1_000, 5)]));
    open_structure(&mut window, conn, "orders", 5);
    window.sent.clear();
    window.tell(Message::Do(Action::ActivateTab(tab)));
    for _ in 0..3 {
        window.redraw();
    }
    // A grid tells its place when it is new, and when that changes.
    let told = |m: &&Message| matches!(m, Message::GridScrolled(..));
    assert_eq!(window.sent.iter().filter(told).count(), 1);
}

// --- What a message reads -------------------------------------------------------

/// What the messages are about.
struct Shown<'a> {
    app: &'a App,
    tab: u64,
    /// The rows that come in again.
    result: ResultSet,
    /// The last row.
    last: usize,
}

/// What happens, the message for it, and whether that is done, which it may not be
/// before. A step that changes nothing that can be asked for has `None`.
type Step = (
    &'static str,
    fn(&Shown<'_>) -> Message,
    Option<fn(&App, u64) -> bool>,
);

/// From where to where cells are selected.
fn selected(app: &App, tab: u64) -> Option<((usize, usize), (usize, usize))> {
    let selection = query(app, tab).selection?;
    Some((selection.anchor, selection.focus))
}

fn last_row(app: &App, tab: u64) -> usize {
    app.shown_rows(tab).map_or(0, |rows| rows.len() - 1)
}

/// The text was made, or the file was written.
fn said(app: &App, _: u64) -> bool {
    let titles: Vec<&str> = app.toasts.iter().map(|t| t.title.as_str()).collect();
    matches!(titles[..], ["Copied to clipboard"] | ["Exported"])
}

fn exports(app: &App, wanted: impl Fn(&ExportDialog) -> bool) -> bool {
    app.export_dialog.as_ref().is_some_and(wanted)
}

fn nothing_open(app: &App, _: u64) -> bool {
    app.menu.is_none()
        && app.export_dialog.is_none()
        && app.row_editor.is_none()
        && app.fk_peek.is_none()
        && app.confirm_delete.is_none()
}

/// How many rows the window with a row has gone through.
fn peeked(app: &App) -> usize {
    app.fk_peek.as_ref().map_or(0, |peek| peek.stack.len())
}

fn csv() -> Options {
    Options {
        dialect: Dialect::MySql,
        header: true,
        table: "t".into(),
        null: "",
    }
}

fn query_done(tab: u64, sets: Vec<ResultSet>, goes_on: bool) -> Response {
    let mut results = Results::from(sets);
    results.goes_on = goes_on;
    Response::QueryDone {
        tab,
        sql: script(Dialect::MySql, "SELECT 1"),
        result: Ok(results),
        lost_session: false,
        in_transaction: None,
        session_database: None,
    }
}

/// Does all that follows from what happened, as [`frame`] does, but the work of the
/// worker on other threads, as in Datadam. What is read there does not count.
fn frame_apart(window: &mut Window) {
    for _ in 0..3 {
        while !window.tasks.is_empty() {
            let task = Task::batch(std::mem::take(&mut window.tasks));
            let Some(actions) = task::into_stream(task) else {
                continue;
            };
            let effects = tokio::spawn(actions.collect::<Vec<_>>());
            for effect in wait_for(effects).unwrap() {
                match effect {
                    Effect::Output(message) => window.tell(message),
                    Effect::Widget(operation) => window.operate(operation),
                    _ => {}
                }
            }
        }
        window.redraw();
    }
}

/// How many cells the app reads for each step, and for the frames after it. With
/// `works` the worker does its part. Without it, nobody answers.
fn cells_read_in(
    window: &mut Window,
    tab: u64,
    result: &ResultSet,
    steps: &[Step],
    works: bool,
) -> Vec<(&'static str, usize, usize)> {
    let step = |(what, message, did): &Step| {
        window.app.toasts.clear();
        let shown = Shown {
            app: &window.app,
            tab,
            result: result.clone(),
            last: result.rows.len() - 1,
        };
        let message = message(&shown);
        let done = |app: &App| did.is_none_or(|did| did(app, tab));
        assert!(did.is_none() || !done(&window.app), "{what}: it is so");
        let before = cells_read();
        window.tell(message);
        let told = cells_read();
        if !works {
            window.tasks.clear();
        }
        frame_apart(window);
        let drawn = cells_read();
        assert!(done(&window.app), "{what}: nothing happened");
        (*what, told - before, drawn - told)
    };
    steps.iter().map(step).collect()
}

/// What can be done with the results of a query. What is in this list and the two
/// below it, and what is not, is said by [`in_the_lists`].
const ON_RESULTS: &[Step] = &[
    (
        "a result",
        |s| {
            let sets = vec![s.result.clone(), s.result.clone()];
            Message::Worker(query_done(s.tab, sets, false))
        },
        Some(|app, tab| query(app, tab).results.len() == 2),
    ),
    ("a frame", |_| Message::Frame(Instant::now()), None),
    (
        "a click on a cell",
        |s| Message::CellPress {
            tab: s.tab,
            row: 1,
            col: 1,
        },
        Some(|app, tab| selected(app, tab) == Some(((1, 1), (1, 1)))),
    ),
    (
        "a drag to the last row",
        |s| Message::CellEnter {
            tab: s.tab,
            row: s.last,
            col: 3,
        },
        Some(|app, tab| selected(app, tab) == Some(((1, 1), (last_row(app, tab), 3)))),
    ),
    (
        "the end of a drag",
        |_| Message::MouseReleased,
        Some(|app, tab| query(app, tab).selection.is_some_and(|s| !s.dragging)),
    ),
    (
        "a copy of a big selection",
        |_| Message::CopySelection,
        Some(said),
    ),
    (
        "a click on a row number",
        |s| Message::RowPress { tab: s.tab, row: 2 },
        Some(|app, tab| selected(app, tab) == Some(((2, 0), (2, 3)))),
    ),
    (
        "a click in the grid",
        |_| Message::PaneClicked(ActivePane::Grid),
        Some(|app, _| app.active_pane() == ActivePane::Grid),
    ),
    (
        "an arrow down",
        |_| Message::NavKey {
            key: Named::ArrowDown,
            shift: false,
        },
        Some(|app, tab| selected(app, tab) == Some(((3, 3), (3, 3)))),
    ),
    (
        "an arrow to the left with Shift",
        |_| Message::NavKey {
            key: Named::ArrowLeft,
            shift: true,
        },
        Some(|app, tab| selected(app, tab) == Some(((3, 3), (3, 2)))),
    ),
    (
        "all selected",
        |_| Message::SelectAll,
        Some(|app, tab| selected(app, tab) == Some(((0, 0), (last_row(app, tab), 3)))),
    ),
    (
        "a copy of all that is selected",
        |_| Message::CopySelection,
        Some(said),
    ),
    (
        "a copy of a cell",
        |s| Message::CopyCell {
            tab: s.tab,
            row: s.last,
            col: 1,
        },
        Some(said),
    ),
    (
        "a copy of a row",
        |s| Message::CopyRow {
            tab: s.tab,
            row: s.last,
        },
        Some(said),
    ),
    (
        "a copy of a result",
        |s| Message::CopyResult(s.tab),
        Some(said),
    ),
    (
        "the menu of a cell",
        |s| {
            Message::ShowMenu(Menu::Cell {
                tab: s.tab,
                row: s.last,
                col: 1,
            })
        },
        Some(|app, _| app.menu.is_some()),
    ),
    (
        "the menu closed",
        |_| Message::CloseMenu,
        Some(nothing_open),
    ),
    (
        "the export dialog",
        |s| Message::OpenExport(s.tab),
        Some(|app, _| exports(app, |_| true)),
    ),
    (
        "an export of all",
        |_| Message::Export(ExportMessage::Scope(Scope::All)),
        Some(|app, _| exports(app, |e| e.scope == Scope::All)),
    ),
    (
        "an export of the selection",
        |_| Message::Export(ExportMessage::Scope(Scope::Selection)),
        Some(|app, _| exports(app, |e| e.scope == Scope::Selection)),
    ),
    (
        "an export without a header",
        |_| Message::Export(ExportMessage::Header(false)),
        Some(|app, _| exports(app, |e| !e.header)),
    ),
    (
        "an export as TSV",
        |_| Message::Export(ExportMessage::Format(Format::Tsv)),
        Some(|app, _| exports(app, |e| e.format == Format::Tsv)),
    ),
    (
        "an export as CSV",
        |_| Message::Export(ExportMessage::Format(Format::Csv)),
        Some(|app, _| exports(app, |e| e.format == Format::Csv)),
    ),
    (
        "an export as JSON",
        |_| Message::Export(ExportMessage::Format(Format::Json)),
        Some(|app, _| exports(app, |e| e.format == Format::Json)),
    ),
    (
        "an export as SQL",
        |_| Message::Export(ExportMessage::Format(Format::SqlInsert)),
        Some(|app, _| exports(app, |e| e.format == Format::SqlInsert)),
    ),
    (
        "the table of an export",
        |_| Message::Export(ExportMessage::Table("t".into())),
        Some(|app, _| exports(app, |e| e.table == "t")),
    ),
    (
        "a copy from the dialog",
        |_| Message::Export(ExportMessage::Copy),
        Some(said),
    ),
    (
        "an export to a file",
        |s| {
            let result = query(s.app, s.tab).selected_result().unwrap().clone();
            Message::ExportLoadedTo(Some(Box::new(LoadedExport {
                block: Block::all(&result),
                result,
                format: Format::Csv,
                options: csv(),
                path: "/nowhere/t.csv".into(),
            })))
        },
        Some(said),
    ),
    (
        "the dialog again",
        |s| Message::OpenExport(s.tab),
        Some(|app, _| exports(app, |_| true)),
    ),
    (
        "the dialog closed",
        |_| Message::Export(ExportMessage::Cancel),
        Some(nothing_open),
    ),
    (
        "a sort",
        |s| Message::SortColumn(s.tab, 1),
        Some(|app, tab| query(app, tab).sort.is_some()),
    ),
    (
        "a sort the other way",
        |s| Message::SortColumn(s.tab, 1),
        Some(|app, tab| query(app, tab).sort.is_some_and(|s| s.descending)),
    ),
    (
        "no sort",
        |s| Message::SortColumn(s.tab, 1),
        Some(|app, tab| query(app, tab).sort.is_none()),
    ),
    (
        "another result",
        |s| Message::SelectResult(s.tab, 1),
        Some(|app, tab| query(app, tab).selected == 1),
    ),
    (
        "another font",
        |_| Message::ToggleMonoGrid,
        Some(|app, _| app.mono_grid),
    ),
    (
        "the header scrolled",
        |s| Message::GridHeaderScrolled(s.tab, 10.0),
        None,
    ),
    (
        "another tab",
        |s| {
            Message::Do(Action::OpenSql {
                conn: s.app.tabs[0].conn,
                database: None,
                sql: "SELECT 2".into(),
            })
        },
        Some(|app, tab| app.active_tab != Some(tab)),
    ),
    (
        "back to the tab",
        |s| Message::Do(Action::ActivateTab(s.tab)),
        Some(|app, tab| app.active_tab == Some(tab)),
    ),
    (
        "another tab closed",
        |s| Message::Do(Action::CloseTab(s.app.tabs[1].id)),
        Some(|app, _| app.tabs.len() == 1),
    ),
];

const ON_A_TABLE: &[Step] = &[
    (
        "a table loaded again",
        |s| Message::Do(Action::ReloadData(s.tab)),
        Some(|app, tab| query(app, tab).running),
    ),
    (
        "the same rows",
        |s| Message::Worker(query_done(s.tab, vec![s.result.clone()], true)),
        Some(|app, tab| !query(app, tab).running),
    ),
    (
        "the table once more",
        |s| Message::Do(Action::ReloadData(s.tab)),
        Some(|app, tab| query(app, tab).running),
    ),
    (
        "other rows",
        |s| Message::Worker(query_done(s.tab, vec![s.result.clone()], false)),
        Some(|app, tab| !query(app, tab).running),
    ),
    (
        "a sort of a table",
        |s| Message::SortColumn(s.tab, 1),
        Some(|app, tab| query(app, tab).running),
    ),
    (
        "the sorted rows",
        |s| Message::Worker(query_done(s.tab, vec![s.result.clone()], false)),
        Some(|app, tab| !query(app, tab).running),
    ),
    (
        "the row that a cell refers to",
        |s| Message::PeekCell {
            tab: s.tab,
            row: s.last,
            col: 2,
        },
        Some(|app, _| app.fk_peek.is_some()),
    ),
    (
        "that row",
        |s| {
            let cells = (0..4).map(|c| Cell::Text(format!("value {c}")));
            let row = (s.result.columns.clone(), cells.collect());
            let id = s.app.fk_peek.as_ref().unwrap().current().id;
            Message::Worker(Response::Referenced(id, Ok(Some(row))))
        },
        Some(|app, _| {
            let peek = app.fk_peek.as_ref();
            peek.is_some_and(|p| matches!(p.current().state, PeekState::Ready { .. }))
        }),
    ),
    (
        "the row that it refers to",
        |_| Message::PeekFollow(2),
        Some(|app, _| peeked(app) == 2),
    ),
    (
        "back from that",
        |_| Message::PeekBack,
        Some(|app, _| peeked(app) == 1),
    ),
    ("that closed", |_| Message::PeekClose, Some(nothing_open)),
    (
        "the editor of a row",
        |s| Message::Do(Action::EditRow(s.tab, s.last)),
        Some(|app, _| app.row_editor.is_some()),
    ),
    ("the editor closed", |_| Message::Escape, Some(nothing_open)),
    (
        "a copy of a row to edit",
        |s| Message::Do(Action::DuplicateRow(s.tab, s.last)),
        Some(|app, _| app.row_editor.is_some()),
    ),
    (
        "that editor closed",
        |_| Message::Escape,
        Some(nothing_open),
    ),
    (
        "a new row",
        |s| Message::Do(Action::AddRow(s.tab)),
        Some(|app, _| app.row_editor.is_some()),
    ),
    ("its editor closed", |_| Message::Escape, Some(nothing_open)),
    (
        "a row to delete",
        |s| Message::Do(Action::DeleteRow(s.tab, s.last)),
        Some(|app, _| app.confirm_delete.is_some()),
    ),
    ("no delete", |_| Message::CancelDelete, Some(nothing_open)),
    (
        "the rows related to a row",
        |s| Message::Do(Action::ShowRelations(s.tab, s.last)),
        Some(|app, tab| app.active_tab != Some(tab)),
    ),
    (
        "back in the history",
        |_| Message::Navigate { forward: false },
        Some(|app, tab| app.active_tab == Some(tab)),
    ),
    (
        "the row behind a cell again",
        |s| Message::PeekCell {
            tab: s.tab,
            row: 0,
            col: 2,
        },
        Some(|app, _| app.fk_peek.is_some()),
    ),
    (
        "its table",
        |_| Message::PeekOpenTable,
        Some(|app, tab| app.active_tab != Some(tab)),
    ),
    (
        "the table closed",
        |s| Message::Do(Action::CloseTab(s.tab)),
        Some(|app, tab| app.tab(tab).is_none()),
    ),
];

/// With a server that answers. `works` is needed for these.
const ON_A_SERVER: &[Step] = &[
    (
        "a run",
        |s| Message::Run {
            tab: s.tab,
            script: false,
        },
        Some(|app, tab| query(app, tab).selected_result().is_some()),
    ),
    (
        "an export of all rows",
        |s| Message::ExportTo {
            tab: s.tab,
            job: Some(Box::new(ExportJob {
                sql: script(Dialect::MySql, "SELECT 1"),
                database: None,
                format: Format::Csv,
                options: csv(),
                path: Some("/nowhere/t.csv".into()),
                line_break: true,
                written: Arc::default(),
            })),
        },
        Some(said),
    ),
    (
        "a table",
        |s| {
            Message::Do(Action::OpenData {
                conn: s.app.tabs[0].conn,
                database: "shop".into(),
                table: "orders".into(),
            })
        },
        Some(|app, _| {
            let shown = app.active_tab.is_some_and(|tab| last_row(app, tab) > 0);
            shown && app.tabs.len() == 2
        }),
    ),
    (
        "no connection",
        |s| Message::Do(Action::Disconnect(s.app.tabs[0].conn)),
        Some(|app, _| !app.conns[&app.tabs[0].conn].is_connected()),
    ),
];

/// Which of the variants of an enum are in the lists: gives the pattern as it is written
/// here. It is a `match` with all of them, so a new variant does not compile until it is
/// here. The function without an argument gives all that are said to be in the lists.
macro_rules! in_the_lists {
    ($name:ident($of:ty), $all:ident: $($listed:pat,)* ; $($not:pat,)*) => {
        fn $name(message: &$of) -> Option<&'static str> {
            match message {
                $($listed => Some(stringify!($listed)),)*
                $($not => None,)*
            }
        }

        const $all: &[&str] = &[$(stringify!($listed)),*];
    };
}

in_the_lists! { message(Message), MESSAGES:
    Message::Frame(_),
    Message::NavKey { .. },
    Message::PaneClicked(_),
    Message::MouseReleased,
    Message::Escape,
    Message::CellPress { .. },
    Message::CellEnter { .. },
    Message::RowPress { .. },
    Message::SelectAll,
    Message::CopySelection,
    Message::CopyCell { .. },
    Message::CopyRow { .. },
    Message::CopyResult(_),
    Message::CloseMenu,
    Message::OpenExport(_),
    Message::ExportTo { .. },
    Message::ExportLoadedTo(_),
    Message::ExportAnswered { .. },
    Message::SortColumn(..),
    Message::SelectResult(..),
    Message::GridScrolled(..),
    Message::GridHeaderScrolled(..),
    Message::ToggleMonoGrid,
    Message::Navigate { .. },
    Message::PeekCell { .. },
    Message::PeekFollow(_),
    Message::PeekBack,
    Message::PeekClose,
    Message::PeekOpenTable,
    Message::CancelDelete,
    Message::Run { .. },
    Message::RunAnswered { .. },
    Message::RowsAnswered { .. },
    ;
    // What is in them is below.
    Message::Worker(_) | Message::Do(_) | Message::Export(_) | Message::ShowMenu(_)
        | Message::Relations(..) | Message::Update(_) | Message::Dialog(_)
        | Message::RowEditor(_),
    // Connections, passwords, and settings of the app.
    Message::ConnectAnswered { .. } | Message::PasswordAnswered { .. }
        | Message::PromptInput(_) | Message::PromptSubmit | Message::PromptCancel
        | Message::ToggleAnimations | Message::SetTheme(_),
    // The window, its menus and panes, and quitting.
    Message::DismissToast(_) | Message::CloseRequested | Message::QuitRequested(_)
        | Message::Exit | Message::QuitAnyway | Message::ShowMenuAt(..)
        | Message::MoveToMenu { .. } | Message::OpenSubmenu { .. } | Message::HoverSubmenu(_)
        | Message::CloseSubmenu | Message::OverMenuEntry { .. } | Message::PaneResized(_)
        | Message::SplitResized(..) | Message::ModifiersChanged(_),
    // A text that is there already.
    Message::Copy(..) | Message::CopyDdl(_) | Message::CopiedInField,
    // The navigator, the log, and the structure of a table.
    Message::Toggle(_) | Message::Select(_) | Message::NavigatorScrolled(_)
        | Message::LogScrolled(_) | Message::StructureAnswered { .. } | Message::CountRows(_)
        | Message::StructureView(..) | Message::StructureScrolled(..) | Message::Ddl(..)
        | Message::PeekScrolled(_),
    // Text in an editor or a field. Enter there loads the rows as `ReloadData` does.
    Message::Editor(..) | Message::UndoEdit { .. } | Message::Completion(..)
        | Message::GoOnFilling(..) | Message::TabInData { .. } | Message::Clause { .. }
        | Message::Limit(..),
    // The answer to a save or a delete. After a change the rows are loaded again.
    Message::EditAnswered { .. } | Message::ConfirmDelete,
    // They only decide whether something in the lists goes on: a run, or a tab that closes.
    Message::RunActive { .. } | Message::ConfirmRun | Message::CancelRun
        | Message::ConfirmDiscard | Message::CancelDiscard,
    // The session of a tab.
    Message::SetDatabase(..) | Message::ToggleCommitMode(_) | Message::EndTransaction { .. },
}

in_the_lists! { action(Action), ACTIONS:
    Action::OpenSql { .. },
    Action::OpenData { .. },
    Action::ReloadData(_),
    Action::ShowRelations(..),
    Action::EditRow(..),
    Action::DuplicateRow(..),
    Action::AddRow(_),
    Action::DeleteRow(..),
    Action::ActivateTab(_),
    Action::CloseTab(_),
    Action::Disconnect(_),
    ;
    // It also closes the tabs of the connection, with their results, as `CloseTab` does:
    // the worker frees them.
    Action::DeleteConnection(_),
    // Connections, and what the navigator and the Structure tab show.
    Action::NewConnection(_) | Action::EditConnection(_) | Action::Connect(_) | Action::RefreshDatabases(_) | Action::LoadTables(..)
        | Action::OpenStructure { .. },
}

in_the_lists! { export(ExportMessage), EXPORTS:
    ExportMessage::Scope(_),
    ExportMessage::Format(_),
    ExportMessage::Header(_),
    ExportMessage::Table(_),
    ExportMessage::Copy,
    ExportMessage::Cancel,
    ;
    // Only the text of the preview, which is of the first rows.
    ExportMessage::Preview(_) | ExportMessage::GoOnFilling(_),
    // Opens a window of the system. `Message::ExportLoadedTo` is what follows from it.
    ExportMessage::Save,
}

in_the_lists! { menu(Menu), MENUS:
    Menu::Cell { .. },
    ;
    Menu::File | Menu::Sql | Menu::View | Menu::Help | Menu::NewConnection | Menu::Conn(_)
        | Menu::Db(..) | Menu::Table(..),
    // Of the drawing of related rows: it has the value.
    Menu::Value(_),
}

in_the_lists! { relations(RelationsMessage), RELATIONS:
    ;
    // The drawing has rows of its own.
    RelationsMessage::Resized(_) | RelationsMessage::Scrolled(..) | RelationsMessage::Press(..)
        | RelationsMessage::ValueMenu(..),
}

in_the_lists! { update(UpdateMessage), UPDATES:
    ;
    // About a new version. Restarting asks about open transactions, not about rows.
    UpdateMessage::Started | UpdateMessage::StartFailed(_) | UpdateMessage::NotRelaunched(..)
        | UpdateMessage::Time(_) | UpdateMessage::CheckNow | UpdateMessage::SetCheck(_)
        | UpdateMessage::SetAuto(_) | UpdateMessage::Update | UpdateMessage::Cancel
        | UpdateMessage::Restart | UpdateMessage::Dismiss | UpdateMessage::ToggleNotes,
}

in_the_lists! { dialog(DialogMessage), DIALOGS:
    ;
    // The form of a connection.
    DialogMessage::Driver(_) | DialogMessage::Name(_) | DialogMessage::Host(_)
        | DialogMessage::Port(_) | DialogMessage::User(_) | DialogMessage::Password(_)
        | DialogMessage::SavePassword(_) | DialogMessage::Database(_)
        | DialogMessage::UseTls(_) | DialogMessage::AcceptInvalidCerts(_)
        | DialogMessage::Mode(_) | DialogMessage::Test | DialogMessage::Save
        | DialogMessage::Cancel,
}

in_the_lists! { row_editor(RowEditorMessage), ROW_EDITORS:
    ;
    // The editor has a row of its own.
    RowEditorMessage::Scrolled(_) | RowEditorMessage::Focused(_) | RowEditorMessage::Line(..)
        | RowEditorMessage::Editor(..) | RowEditorMessage::GoOnFilling(..)
        | RowEditorMessage::Null(..) | RowEditorMessage::Bool(..)
        | RowEditorMessage::UseDefault(_) | RowEditorMessage::OpenPicker(_)
        | RowEditorMessage::Picker(_) | RowEditorMessage::Save | RowEditorMessage::Back
        | RowEditorMessage::Cancel,
}

in_the_lists! { response(Response), RESPONSES:
    Response::QueryDone { .. },
    Response::Sorted { .. },
    Response::TextMade { .. },
    Response::ExportedLoaded(_),
    Response::Exported { .. },
    Response::Referenced(..),
    Response::Analysed { .. },
    Response::Disconnected(_),
    ;
    // Connections, passwords, settings and updates.
    Response::Connected(..) | Response::NeedPassword(..) | Response::PasswordSaved(..)
        | Response::PasswordRemoved(..) | Response::TestResult(_) | Response::Saved { .. }
        | Response::UpdateChecked(_) | Response::UpdatePrepared(_)
        | Response::UpdateInstalled(_) | Response::UpdateRelaunched(_)
        | Response::UpdateCleanedUp,
    // Names of databases, tables, columns and keys, and what is known of one table.
    Response::Databases(..) | Response::Tables(..) | Response::Structure(..)
        | Response::TableProps(..) | Response::RowCount(..) | Response::ForeignKeys { .. }
        | Response::SchemaLoaded { .. },
    // The drawing, the editor and the fields of a table have what they show themselves.
    // After a change the rows are loaded again.
    Response::RowLookup { .. } | Response::RowFetched { .. } | Response::EditDone { .. }
        | Response::OnOneLine { .. },
    // The session of a tab.
    Response::TransactionEnded { .. } | Response::SessionClosed(_),
}

/// What this message is in the lists, with what is in it.
fn listed(sent: &Message) -> [Option<&'static str>; 2] {
    let inside = match sent {
        Message::Do(what) => action(what),
        Message::Export(what) => export(what),
        Message::ShowMenu(what) => menu(what),
        Message::Relations(_, what) => relations(what),
        Message::Update(what) => update(what),
        Message::Dialog(what) => dialog(what),
        Message::RowEditor(what) => row_editor(what),
        Message::Worker(answer)
        | Message::RunAnswered {
            response: answer, ..
        }
        | Message::RowsAnswered {
            response: answer, ..
        }
        | Message::ExportAnswered {
            response: answer, ..
        } => response(answer),
        _ => None,
    };
    [message(sent), inside]
}

/// Tabs on a server that gives this result for each query, with more rows behind it.
fn served(result: &ResultSet) -> (Window, u64) {
    let mut db = FakeDatabase::with_flavor(DriverKind::MySql);
    db.result = ResultSet {
        truncated: true,
        ..result.clone()
    };
    let mut app = app_with(Ports {
        connector: Arc::new(FakeConnector::to(Arc::new(db))),
        ..datadam_core::testing::ports()
    });
    app.motion.enabled = false;
    let mut config = ConnectionConfig::new(DriverKind::MySql);
    config.password = "secret".into();
    let conn = config.id;
    app.config.upsert(config);
    let mut window = Window::new(app, (1200.0, 700.0));
    window.tell(Message::Do(Action::OpenSql {
        conn,
        database: None,
        sql: "SELECT 1".into(),
    }));
    frame(&mut window);
    let tab = window.app.active_tab.unwrap();
    (window, tab)
}

/// The cells that are read must be as many for 1,000 rows as for 100,000. A walk over
/// the first few of them passes, also when it stops only just below 1,000.
#[test]
fn no_message_reads_more_of_a_bigger_result() {
    // An export needs it.
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _inside = runtime.enter();
    let sent = Rc::new(RefCell::new(BTreeSet::new()));
    let read = |rows: usize| {
        let cell = |r: usize, c| Cell::Text(format!("{r:06} {c}"));
        let mut result = set(0, 4);
        let cells = (0..rows).map(|r| (0..4).map(|c| cell(r, c)).collect());
        result.rows = cells.collect::<Vec<Vec<_>>>().into();
        // As the worker does.
        result.rows.widest();

        let watch = |window: &mut Window| {
            let sent = sent.clone();
            window.watch = Some(Box::new(move |message| {
                sent.borrow_mut()
                    .extend(listed(message).into_iter().flatten());
            }));
        };
        let (mut window, tab) = grid(result.clone());
        watch(&mut window);
        let mut read = cells_read_in(&mut window, tab, &result, ON_RESULTS, true);
        for part in [0.5, 1.0, 0.0] {
            let before = cells_read();
            let y = part * rows as f32 * ROW_HEIGHT;
            scroll_to(&mut window, grid_body_id(tab), 0.0, y);
            read.push(("scrolling", cells_read() - before, 0));
        }
        let close: Step = (
            "the tab closed",
            |s| Message::Do(Action::CloseTab(s.tab)),
            Some(|app, tab| app.tab(tab).is_none()),
        );
        read.extend(cells_read_in(&mut window, tab, &result, &[close], true));

        let (mut window, tab) = served(&result);
        watch(&mut window);
        read.extend(cells_read_in(&mut window, tab, &result, ON_A_SERVER, true));

        let (mut window, tab) = data(result.clone(), "n2");
        watch(&mut window);
        let shown = query(&window.app, tab)
            .selected_result()
            .unwrap()
            .rows
            .clone();
        assert_eq!(shown.len(), rows);
        let result = ResultSet {
            columns: query(&window.app, tab).results[0].columns.clone(),
            ..result
        };
        read.extend(cells_read_in(&mut window, tab, &result, ON_A_TABLE, false));
        read
    };
    let (few, many) = (read(1_000), read(100_000));
    let more = few.iter().zip(&many).filter(|(few, many)| few != many);
    let more: Vec<_> = more.collect();
    assert!(more.is_empty(), "with 1,000 and 100,000 rows: {more:#?}");
    assert!(few.iter().any(|(_, _, drawn)| *drawn > 0), "{few:?}");

    let all = [
        MESSAGES,
        ACTIONS,
        EXPORTS,
        MENUS,
        RELATIONS,
        UPDATES,
        DIALOGS,
        ROW_EDITORS,
        RESPONSES,
    ];
    let all = all.concat();
    let sent = sent.borrow();
    let missing: Vec<_> = all.iter().filter(|what| !sent.contains(*what)).collect();
    assert!(missing.is_empty(), "never sent: {missing:?}");
}
