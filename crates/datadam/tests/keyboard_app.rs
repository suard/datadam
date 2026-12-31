//! Keyboard navigation between panes, in the grid and in the navigator,
//! driven through `App::update` with worker responses fed in directly.

use datadam::app::{
    Action, ActivePane, App, CompletionMessage, GridSelection, Message, Node, StructureView,
    TabKind,
};
use datadam::ui::highlight::COLOURED;
use datadam::worker::Response;
use datadam_core::domain::{
    Cell, ColumnMeta, Dialect, ResultSet, ServerInfo, TableInfo, TableKind,
};
use datadam_core::domain::{ConnId, ConnectionConfig, DriverKind, TableStructure};
use datadam_core::testing::script;
use iced::keyboard::key::Named;
use iced::widget::text_editor::{self, Edit, Motion};
use iced::{Point, Rectangle, Size};

mod window;
use window::{Window, app_with};

fn app() -> App {
    app_with(datadam_core::testing::ports())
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
            .collect::<Vec<_>>()
            .into(),
        truncated: false,
        affected_rows: 0,
        last_insert_id: None,
        elapsed: std::time::Duration::ZERO,
    }
}

fn finish(app: &mut App, tab: u64, rs: ResultSet) {
    let _ = app.update(Message::Worker(Response::QueryDone {
        tab,
        sql: script(Dialect::MySql, "SELECT 1"),
        result: Ok(vec![rs].into()),
        lost_session: false,
        in_transaction: None,
        session_database: None,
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

fn table(name: &str) -> TableInfo {
    TableInfo {
        name: name.into(),
        kind: TableKind::Table,
        engine: None,
        rows_estimate: None,
        comment: String::new(),
    }
}

/// Connection "Shop" expanded with databases a and b; a expanded with t1, t2.
fn tree() -> (App, ConnId) {
    let mut app = app();
    let id = connected(&mut app);
    let _ = app.update(Message::Toggle(Node::Conn(id)));
    let _ = app.update(Message::Worker(Response::Databases(
        id,
        Ok(vec!["a".into(), "b".into()]),
    )));
    let _ = app.update(Message::Toggle(Node::Db(id, "a".into())));
    let _ = app.update(Message::Worker(Response::Tables(
        id,
        "a".into(),
        Ok(vec![table("t1"), table("t2")]),
    )));
    (app, id)
}

fn db(id: ConnId, name: &str) -> Node {
    Node::Db(id, name.into())
}

fn tbl(id: ConnId, name: &str) -> Node {
    Node::Table(id, "a".into(), name.into())
}

#[test]
fn navigator_nodes_follow_the_tree() {
    let (app, id) = tree();
    assert_eq!(
        app.navigator_nodes(),
        vec![
            Node::Conn(id),
            db(id, "a"),
            tbl(id, "t1"),
            tbl(id, "t2"),
            db(id, "b"),
        ]
    );
}

#[test]
fn down_and_up_move_the_selection() {
    let (mut app, id) = tree();
    app.selected = None;
    key(&mut app, Named::ArrowDown);
    assert_eq!(app.selected, Some(Node::Conn(id)));
    key(&mut app, Named::ArrowDown);
    assert_eq!(app.selected, Some(db(id, "a")));
    key(&mut app, Named::ArrowUp);
    assert_eq!(app.selected, Some(Node::Conn(id)));
    key(&mut app, Named::ArrowUp);
    assert_eq!(app.selected, Some(Node::Conn(id)));
}

#[test]
fn right_expands_then_enters_left_collapses_then_leaves() {
    let (mut app, id) = tree();
    app.selected = Some(db(id, "b"));
    key(&mut app, Named::ArrowRight);
    assert!(app.expanded.contains(&db(id, "b")));

    app.selected = Some(db(id, "a"));
    key(&mut app, Named::ArrowRight);
    assert_eq!(app.selected, Some(tbl(id, "t1")));
    key(&mut app, Named::ArrowLeft);
    assert_eq!(app.selected, Some(db(id, "a")));
    key(&mut app, Named::ArrowLeft);
    assert!(!app.expanded.contains(&db(id, "a")));
    assert_eq!(app.selected, Some(db(id, "a")));
}

#[test]
fn enter_on_a_table_opens_its_data() {
    let (mut app, id) = tree();
    app.selected = Some(tbl(id, "t1"));
    key(&mut app, Named::Enter);
    let tab = app.tab(app.active_tab.expect("a tab")).unwrap();
    assert!(matches!(&tab.kind, datadam::app::TabKind::Data(d) if d.table == "t1"));
    assert_eq!(app.active_pane(), ActivePane::Navigator);
}

#[test]
fn enter_on_a_database_toggles_it() {
    let (mut app, id) = tree();
    app.selected = Some(db(id, "a"));
    key(&mut app, Named::Enter);
    assert!(!app.expanded.contains(&db(id, "a")));
    key(&mut app, Named::Enter);
    assert!(app.expanded.contains(&db(id, "a")));
}

#[test]
fn a_connecting_connection_has_no_child_nodes() {
    let mut app = app();
    let mut c = ConnectionConfig::new(DriverKind::MariaDb);
    c.password = "secret".into();
    let id = c.id;
    app.config.upsert(c);
    let _ = app.update(Message::Toggle(Node::Conn(id)));
    assert_eq!(app.navigator_nodes(), vec![Node::Conn(id)]);
}

/// Through the real view: with a SQL tab on screen and nothing focused, Tab
/// is not used by any widget (so the app moves the pane) and the SQL stays.
#[test]
fn tab_reaches_the_app_while_the_sql_editor_has_no_focus() {
    let (app, _) = sql_tab(3);
    let mut ui = iced_test::Simulator::with_size(
        datadam::ui::style::settings(),
        (1280.0, 800.0),
        app.view(),
    );
    let status = ui.tap_key(Named::Tab);
    assert_eq!(status, iced::event::Status::Ignored);
    let sent: Vec<Message> = ui.into_messages().collect();
    assert!(
        !sent.iter().any(|m| matches!(m, Message::Editor(..))),
        "{sent:?}"
    );
}

/// Scrolling the header row (with the mouse over it) moves the grid along.
#[test]
fn scrolling_the_header_scrolls_the_grid() {
    let (mut app, tab) = sql_tab(3);
    let _ = app.update(Message::GridHeaderScrolled(tab, 120.0));
    let q = app.tab(tab).unwrap().kind.query().unwrap();
    assert_eq!(q.scroll.x, 120.0);
}

/// The header row reports a scroll instead of moving on its own.
#[test]
fn the_header_row_reports_its_scroll() {
    let (mut app, tab) = sql_tab(3);
    // Wider than the window, so there is something to scroll.
    let mut wide = result(1);
    wide.columns = (0..40)
        .map(|i| ColumnMeta {
            name: format!("column_{i}"),
            type_name: "INT".into(),
            origin: None,
        })
        .collect();
    wide.rows = vec![(0..40).map(|_| Cell::Text("x".into())).collect()].into();
    finish(&mut app, tab, wide);
    let mut ui = iced_test::Simulator::with_size(
        datadam::ui::style::settings(),
        (1280.0, 800.0),
        app.view(),
    );
    let header = ui.find("column_3").expect("the column header").bounds();
    ui.point_at(header.center());
    let _ = ui.simulate([iced::Event::Mouse(iced::mouse::Event::WheelScrolled {
        delta: iced::mouse::ScrollDelta::Pixels { x: -40.0, y: 0.0 },
    })]);
    let sent: Vec<Message> = ui.into_messages().collect();
    assert!(
        sent.iter()
            .any(|m| matches!(m, Message::GridHeaderScrolled(t, _) if *t == tab)),
        "{sent:?}"
    );
}

const LINE: &str = "SELECT a, b FROM orders;\n";

/// A window with a SQL tab that holds this text.
fn editor_with(sql: &str) -> (Window, u64) {
    let (mut app, tab) = sql_tab(3);
    let conn = app.tab(tab).unwrap().conn;
    let task = app.update(Message::Do(Action::OpenSql {
        conn,
        database: None,
        sql: sql.into(),
    }));
    let tab = app.active_tab.unwrap();
    let mut window = Window::new(app, (1280.0, 800.0));
    window.tasks.push(task);
    (window, tab)
}

fn act(window: &mut Window, tab: u64, action: text_editor::Action) {
    window.tell(Message::Editor(tab, action));
}

fn paste(window: &mut Window, tab: u64, text: &str) {
    let edit = Edit::Paste(std::sync::Arc::new(text.into()));
    act(window, tab, text_editor::Action::Edit(edit));
}

fn text(window: &Window, tab: u64) -> String {
    match &window.app.tab(tab).unwrap().kind {
        TabKind::Sql(s) => s.editor.text(),
        TabKind::Structure(s) => s.ddl.text(),
        _ => panic!("no editor"),
    }
}

fn is_filling(window: &Window, tab: u64) -> bool {
    matches!(&window.app.tab(tab).unwrap().kind, TabKind::Sql(s) if s.is_filling())
}

#[test]
fn a_large_paste_replaces_the_selection() {
    let large = LINE.repeat(30_000);
    let (mut window, tab) = editor_with("one two three");
    act(
        &mut window,
        tab,
        text_editor::Action::Move(Motion::WordRight),
    );
    act(
        &mut window,
        tab,
        text_editor::Action::Select(Motion::WordRight),
    );
    paste(&mut window, tab, &large);
    assert!(is_filling(&window, tab));
    window.fill_up();
    assert!(!is_filling(&window, tab));
    assert!(text(&window, tab) == format!("one{large} three"));
    // The caret is behind what was pasted.
    act(
        &mut window,
        tab,
        text_editor::Action::Edit(Edit::Insert('x')),
    );
    assert!(text(&window, tab) == format!("one{large}x three"));
}

#[test]
fn keys_wait_for_a_large_paste() {
    let large = LINE.repeat(30_000);
    let (mut window, tab) = editor_with("ab");
    act(&mut window, tab, text_editor::Action::Move(Motion::Right));
    paste(&mut window, tab, &large);
    let mut updates = 0;
    while is_filling(&window, tab) {
        let before = text(&window, tab);
        for action in [
            text_editor::Action::Edit(Edit::Insert('x')),
            text_editor::Action::Edit(Edit::Backspace),
            text_editor::Action::Edit(Edit::Paste(std::sync::Arc::new("y".into()))),
            text_editor::Action::Move(Motion::DocumentStart),
            text_editor::Action::SelectAll,
            text_editor::Action::Click(Point::ORIGIN),
            text_editor::Action::Drag(Point::new(50.0, 50.0)),
            text_editor::Action::Scroll { lines: -3 },
        ] {
            act(&mut window, tab, action);
        }
        window.tell(Message::Completion(tab.into(), CompletionMessage::Ask));
        assert!(window.app.completion.is_none());
        window.tell(Message::UndoEdit { tab, redo: false });
        window.tell(Message::UndoEdit { tab, redo: true });
        assert!(text(&window, tab) == before);
        assert!(window.go_on_filling());
        updates += 1;
    }
    assert!(updates >= 2, "{updates}");
    assert!(text(&window, tab) == format!("a{large}b"));
    act(
        &mut window,
        tab,
        text_editor::Action::Edit(Edit::Insert('x')),
    );
    assert!(text(&window, tab) == format!("a{large}xb"));
}

#[test]
fn a_filling_editor_does_not_run() {
    let (mut window, tab) = editor_with(&LINE.repeat(30_000));
    let runs = |window: &Window| {
        let sent = |m: &&Message| matches!(m, Message::Run { .. });
        window.sent.iter().filter(sent).count()
    };
    assert!(is_filling(&window, tab));
    for message in [
        Message::Run { tab, script: false },
        Message::Run { tab, script: true },
        Message::RunActive { script: true },
    ] {
        assert!(window::answers(window.app.update(message)).is_empty());
    }
    for label in ["▶ Run", "⏩ Script"] {
        window.click(label);
    }
    assert_eq!(runs(&window), 0);
    assert!(!window.app.tab(tab).unwrap().kind.query().unwrap().running);

    window.fill_up();
    window.click("⏩ Script");
    assert_eq!(runs(&window), 1);
    assert!(matches!(&window.app.tab(tab).unwrap().kind, TabKind::Sql(s) if s.is_analysing()));
}

/// Only what is laid out is on time: a text that is not on screen waits.
#[test]
fn a_tab_in_the_background_fills_once_it_is_shown() {
    let large = LINE.repeat(30_000);
    let (mut window, tab) = editor_with(&large);
    let conn = window.app.tab(tab).unwrap().conn;
    window.tell(Message::Do(Action::OpenSql {
        conn,
        database: None,
        sql: "SELECT 2".into(),
    }));
    window.fill_up();
    assert!(is_filling(&window, tab));
    assert!(text(&window, tab).len() <= datadam::ui::fill::AT_ONCE);
    window.tell(Message::Do(Action::ActivateTab(tab)));
    window.fill_up();
    assert!(text(&window, tab) == large);
}

#[test]
fn a_tab_can_close_while_text_goes_in() {
    let (mut window, tab) = editor_with("");
    paste(&mut window, tab, &LINE.repeat(60_000));
    assert!(window.go_on_filling());
    assert!(is_filling(&window, tab));
    // Leaves the next piece on its way.
    let next = std::mem::take(&mut window.tasks);
    let _ = window.app.update(Message::Do(Action::CloseTab(tab)));
    assert!(window.app.tab(tab).is_none());
    window.tasks = next;
    assert!(window.go_on_filling());
    assert!(!window.go_on_filling());
}

#[test]
fn a_large_ddl_goes_in_once_it_is_shown_and_is_copied_whole() {
    let ddl = LINE.repeat(30_000);
    let (mut app, id) = tree();
    let _ = app.update(Message::Do(Action::OpenStructure {
        conn: id,
        database: "a".into(),
        table: "t1".into(),
    }));
    let tab = app.active_tab.unwrap();
    let structure = TableStructure {
        columns: Vec::new(),
        indexes: Vec::new(),
        ddl: ddl.clone(),
    };
    let _ = app.update(Message::Worker(Response::Structure(tab, Ok(structure))));
    let mut window = Window::new(app, (1280.0, 800.0));
    window.fill_up();
    assert!(text(&window, tab).len() <= datadam::ui::fill::AT_ONCE);
    window.tell(Message::StructureView(tab, StructureView::Ddl));
    assert!(window.go_on_filling());
    let before = text(&window, tab);
    window.tell(Message::Ddl(tab, text_editor::Action::SelectAll));
    #[allow(clippy::disallowed_methods, reason = "a test waits for the app")]
    let copied = iced_test::futures::futures::executor::block_on(window::run(
        window.app.update(Message::CopyDdl(tab)),
    ));
    assert!(copied.copied == [ddl.clone()]);
    assert!(before.len() < ddl.len());
    window.fill_up();
    assert!(text(&window, tab) == ddl);
}

/// It would go into an editor that was never laid out, which takes long.
#[test]
fn a_late_piece_does_not_go_into_a_newer_text() {
    let (mut app, id) = tree();
    let _ = app.update(Message::Do(Action::OpenStructure {
        conn: id,
        database: "a".into(),
        table: "t1".into(),
    }));
    let tab = app.active_tab.unwrap();
    let structure = |ddl: &str| {
        let structure = TableStructure {
            columns: Vec::new(),
            indexes: Vec::new(),
            ddl: ddl.into(),
        };
        Message::Worker(Response::Structure(tab, Ok(structure)))
    };
    let _ = app.update(structure(&LINE.repeat(60_000)));
    let mut window = Window::new(app, (1280.0, 800.0));
    window.tell(Message::StructureView(tab, StructureView::Ddl));
    assert!(window.go_on_filling());
    let late = window::answers(iced::Task::batch(std::mem::take(&mut window.tasks)));
    assert!(late.iter().any(|m| matches!(m, Message::GoOnFilling(..))));
    let newer = "ALTER TABLE t;\n".repeat(30_000);
    window.tell(structure(&newer));
    for message in late {
        window.tell(message);
    }
    assert!(text(&window, tab).len() <= datadam::ui::fill::AT_ONCE);
    window.fill_up();
    assert!(text(&window, tab) == newer);

    // The same for SQL that was replaced as a whole.
    let (mut window, tab) = editor_with(&LINE.repeat(30_000));
    assert!(window.go_on_filling());
    let late = window::answers(iced::Task::batch(std::mem::take(&mut window.tasks)));
    for message in &late {
        window.tell(message.clone());
    }
    window.fill_up();
    act(&mut window, tab, text_editor::Action::SelectAll);
    paste(&mut window, tab, &newer);
    for message in late {
        window.tell(message);
    }
    assert!(text(&window, tab).len() <= datadam::ui::fill::AT_ONCE);
    window.fill_up();
    assert!(text(&window, tab) == newer);
}

/// How many pixels of the text have a colour. The text starts at the top.
fn coloured(window: &mut Window) -> usize {
    window.fill_up();
    let theme = window.app.theme().unwrap_or(iced::Theme::Dark);
    let part = Rectangle::new(Point::new(300.0, 150.0), Size::new(500.0, 150.0));
    let pixels = window.pixels(&theme, 1.0).part(part);
    let has_colour = |p: &&[u8; 3]| p.iter().max().unwrap() - p.iter().min().unwrap() > 60;
    pixels.iter().filter(has_colour).count()
}

#[test]
fn a_text_above_the_limit_has_no_colours_until_it_is_smaller() {
    let below = LINE.repeat(COLOURED / LINE.len());
    let (mut window, tab) = editor_with(&below);
    let with_colours = coloured(&mut window);
    assert!(with_colours > 200, "{with_colours}");
    act(
        &mut window,
        tab,
        text_editor::Action::Move(Motion::DocumentEnd),
    );
    paste(&mut window, tab, LINE);
    act(
        &mut window,
        tab,
        text_editor::Action::Move(Motion::DocumentStart),
    );
    assert_eq!(coloured(&mut window), 0);
    // Also when it opens like that.
    let (mut opened, _) = editor_with(&format!("{below}{LINE}"));
    assert_eq!(coloured(&mut opened), 0);

    window.tell(Message::UndoEdit { tab, redo: false });
    act(
        &mut window,
        tab,
        text_editor::Action::Move(Motion::DocumentStart),
    );
    assert_eq!(coloured(&mut window), with_colours);
}

/// iced only knows where the last edit was, and colours from there on.
#[test]
fn what_is_pasted_in_pieces_has_colours() {
    let (mut window, tab) = editor_with(LINE);
    let one_line = coloured(&mut window);
    // Three pieces, before the line that is there.
    paste(&mut window, tab, &LINE.repeat(150));
    act(
        &mut window,
        tab,
        text_editor::Action::Move(Motion::DocumentStart),
    );
    let many = coloured(&mut window);
    let (mut opened, _) = editor_with(&LINE.repeat(151));
    assert_eq!(many, coloured(&mut opened));
    assert!(many > one_line);
}
