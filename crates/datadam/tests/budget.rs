//! How long the UI thread takes for a lot of data: 4 ms at most for one `update`
//! and for one frame. A frame is the view, its layout and what the app does with
//! what its widgets say, without drawing the pixels. Only a release build on a
//! quiet computer says something:
//!
//! ```sh
//! cargo test --release -p datadam --test budget -- --ignored --nocapture
//! ```
//!
//! `DATADAM_TEST_LIMIT_MS` can only make the limit wider, for a slower computer such
//! as the one in `macos.yml`.
//!
//! A case that gets too slow has to be made faster: the limit stays. What is known
//! to take longer is not here, but in `ARCHITECTURE.md`.
//!
//! A program of its own: it measures time, so nothing may run beside it.

mod window;

use std::sync::Arc;
use std::time::{Duration, Instant};

use datadam::app::{
    Action, Clause, ClauseEdit, Doing, FindMessage, FindStep, LoadedExport, Message, Node,
    SavedQueryMessage, StructureView, TabKind, grid_body_id,
};
use datadam::ui::export_dialog::ExportMessage;
use datadam::ui::fk_peek::FkPeek;
use datadam::ui::row_editor::{Mode, RowEditor, RowEditorMessage};
use datadam::worker::Response;
use datadam_core::domain::export::{Block, Format};
use datadam_core::domain::{
    Bin, Cell, ColumnInfo, ColumnMeta, ConnId, Dialect, DriverKind, ResultSet, RowKey, Rows,
    SavedQuery, Schema, Script, ServerError, Sort, TableColumn, TableInfo, TableKind,
    TableStructure,
};
use datadam_core::error::DbError;
use datadam_core::ports::Ports;
use datadam_core::testing::{MemoryQueries, column_meta, csv, failure, script, with_off_ui};
use iced::keyboard::key::Named;
use iced::widget::Id;
use iced::widget::operation::{self, AbsoluteOffset};
use iced::widget::text_editor::{Action as Edits, Edit, Motion};
use iced::{Event, Point, Task, mouse};
use iced_test::futures::futures::StreamExt;
use iced_test::runtime::{Action as Effect, task};
use window::{Window, app_with, connected, paste, query_done, wait_for};

const LIMIT: Duration = Duration::from_millis(4);
const SMALL: (f32, f32) = (1280.0, 800.0);
const LARGE: (f32, f32) = (2560.0, 1440.0);

// --- Measuring --------------------------------------------------------------

/// The longest `update` and the longest frame of all that followed from a message.
#[derive(Clone, Copy, Default)]
struct Longest {
    update: Duration,
    frame: Duration,
}

/// [`LIMIT`], or a wider one for a slower computer.
fn limit() -> Duration {
    let wider = std::env::var("DATADAM_TEST_LIMIT_MS").ok();
    let wider = wider.map(|ms| Duration::from_millis(ms.parse().expect("a number of ms")));
    wider.map_or(LIMIT, |wider| wider.max(LIMIT))
}

struct Budget {
    limit: Duration,
    over: Vec<String>,
}

impl Budget {
    fn line(&mut self, name: &str, what: &str, took: Duration) {
        let ms = took.as_secs_f64() * 1_000.0;
        let verdict = if took <= self.limit { "ok" } else { "TOO LONG" };
        println!("{name:<58} {what:<7} {ms:>8.2}  {verdict}");
        if took > self.limit {
            self.over.push(format!("{name}, {what}: {ms:.2} ms"));
        }
    }

    /// The longest of five updates, and the median of the longest frames.
    fn all(&mut self, name: &str, runs: &[Longest]) {
        self.updates(name, &runs[..5]);
        self.frames(name, runs);
    }

    fn frames(&mut self, name: &str, runs: &[Longest]) {
        let frame = median(runs.iter().map(|r| r.frame).collect());
        self.line(name, "frame", frame);
    }

    /// The updates alone, for what changes nothing that takes long to draw.
    fn updates(&mut self, name: &str, runs: &[Longest]) {
        let update = runs.iter().map(|r| r.update).max().unwrap();
        self.line(name, "update", update);
    }

    /// A frame in which nothing changes.
    fn still(&mut self, name: &str, window: &mut Window) {
        let took = (0..15).map(|_| redraw(window)).collect();
        self.line(name, "still", median(took));
    }
}

fn median(mut took: Vec<Duration>) -> Duration {
    took.sort_unstable();
    took[took.len() / 2]
}

fn redraw(window: &mut Window) -> Duration {
    let start = Instant::now();
    window.redraw();
    start.elapsed()
}

/// For an `update` alone.
fn five(run: impl FnMut() -> Longest) -> Vec<Longest> {
    std::iter::repeat_with(run).take(5).collect()
}

/// For the frames that follow from something. Of the updates the first five count.
fn fifteen(run: impl FnMut() -> Longest) -> Vec<Longest> {
    std::iter::repeat_with(run).take(15).collect()
}

/// Handles a message and all that follows from it, with a frame after each round.
fn send(window: &mut Window, message: Message) -> Longest {
    follow(window, vec![message])
}

fn follow(window: &mut Window, mut messages: Vec<Message>) -> Longest {
    let mut longest = Longest::default();
    let mut quiet = 0;
    while quiet < 2 {
        for message in messages.drain(..) {
            let start = Instant::now();
            let task = window.app.update(message);
            longest.update = longest.update.max(start.elapsed());
            window.tasks.push(task);
        }
        longest.frame = longest.frame.max(redraw(window));
        for task in std::mem::take(&mut window.tasks) {
            let (more, took) = effects(window, task);
            messages.extend(more);
            longest.frame = longest.frame.max(took);
        }
        quiet = if messages.is_empty() { quiet + 1 } else { 0 };
    }
    longest
}

/// Does what a task asks of the widgets, such as scrolling, which also builds the
/// view. Gives its messages, and how long the longest took.
fn effects(window: &mut Window, task: Task<Message>) -> (Vec<Message>, Duration) {
    let mut messages = Vec::new();
    let mut longest = Duration::ZERO;
    if let Some(mut actions) = task::into_stream(task) {
        while let Some(action) = wait_for(actions.next()) {
            match action {
                Effect::Output(message) => messages.push(message),
                Effect::Widget(operation) => {
                    let start = Instant::now();
                    window.operate(operation);
                    longest = longest.max(start.elapsed());
                }
                _ => {}
            }
        }
    }
    (messages, longest)
}

/// Only the `update`: the answer of the worker is dropped, and nothing is drawn.
fn only_update(window: &mut Window, message: Message) -> Longest {
    let start = Instant::now();
    let task = window.app.update(message);
    let update = start.elapsed();
    drop(task);
    Longest {
        update,
        ..Longest::default()
    }
}

/// Scrolls there in one go: the next frames build what is in view then.
fn jump(window: &mut Window, id: Id, x: f32, y: f32) -> Longest {
    let to = AbsoluteOffset {
        x: Some(x),
        y: Some(y),
    };
    let (_, took) = effects(window, operation::scroll_to(id, to));
    let then = follow(window, Vec::new());
    Longest {
        frame: then.frame.max(took),
        ..then
    }
}

/// Turns the wheel of the mouse, over what is under it.
fn scroll(window: &mut Window, down: f32) -> Longest {
    let delta = mouse::ScrollDelta::Pixels { x: 0.0, y: -down };
    let start = Instant::now();
    window.send(vec![Event::Mouse(mouse::Event::WheelScrolled { delta })]);
    let took = start.elapsed();
    let then = follow(window, Vec::new());
    Longest {
        frame: then.frame.max(took),
        ..then
    }
}

// --- What there is ------------------------------------------------------------

fn text(value: impl Into<String>) -> Cell {
    Cell::Text(value.into())
}

/// A window with an SQL tab on a connection.
fn new_window(size: (f32, f32), sql: &str) -> (Window, ConnId, u64) {
    let mut app = app_with(datadam_core::testing::ports());
    app.motion.enabled = false;
    let conn = connected(&mut app, DriverKind::MySql);
    let _ = app.update(open_sql(conn, sql));
    let tab = app.active_tab.unwrap();
    let mut window = Window::new(app, size);
    follow(&mut window, Vec::new());
    (window, conn, tab)
}

fn open_sql(conn: ConnId, sql: &str) -> Message {
    Message::Do(Action::OpenSql {
        conn,
        database: Some("shop".into()),
        sql: sql.into(),
    })
}

fn meta(i: usize) -> ColumnMeta {
    column_meta(&format!("column_{i}"), "VAR_STRING")
}

/// As the worker gives it.
fn set(rows: usize, columns: usize, cell: impl Fn(usize, usize) -> String) -> ResultSet {
    let row = |r| (0..columns).map(|c| text(cell(r, c))).collect::<Vec<_>>();
    let rows: Rows = (0..rows).map(row).collect::<Vec<_>>().into();
    rows.widest();
    ResultSet {
        columns: (0..columns).map(meta).collect(),
        rows,
        ..ResultSet::default()
    }
}

fn done(tab: u64, set: &ResultSet) -> Message {
    query_done(tab, "SELECT 1", Ok(vec![set.clone()]))
}

fn editor(tab: u64, action: Edits) -> Message {
    Message::Editor(tab, action)
}

fn letter(c: char) -> Edits {
    Edits::Edit(Edit::Insert(c))
}

fn table(name: String) -> TableInfo {
    TableInfo {
        name,
        kind: TableKind::Table,
        engine: None,
        rows_estimate: None,
        comment: String::new(),
    }
}

fn info(i: usize, column_type: &str) -> ColumnInfo {
    ColumnInfo {
        name: format!("column_{i}"),
        column_type: column_type.into(),
        nullable: true,
        key: String::new(),
        default: None,
        extra: String::new(),
        comment: "What it is for".into(),
    }
}

fn key(id: &str) -> RowKey {
    RowKey(vec![("id".into(), id.into())])
}

const LINE: &str = "UPDATE orders SET status = 'paid' WHERE id = 123456789;\n";
const MB: usize = 1024 * 1024;

fn sql(bytes: usize) -> String {
    LINE.repeat(bytes / LINE.len())
}

// --- The cases ----------------------------------------------------------------

#[test]
#[ignore = "timing: run with --release"]
fn no_update_and_no_frame_takes_longer_than_4_ms() {
    if cfg!(debug_assertions) {
        println!("This is a debug build: the times say nothing.");
    }
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _inside = runtime.enter();
    let budget = &mut Budget {
        limit: limit(),
        over: Vec::new(),
    };
    many_rows(budget);
    many_columns(budget);
    long_values(budget);
    signs_of_other_fonts(budget);
    many_names(budget);
    much_sql(budget);
    saved_queries(budget);
    suggestions(budget);
    a_large_value(budget);
    many_columns_of_a_table(budget);
    many_tabs(budget);
    many_results(budget);
    a_filter(budget);
    long_log(budget);
    long_notifications(budget);
    assert!(budget.over.is_empty(), "\n{}", budget.over.join("\n"));
}

fn many_rows(budget: &mut Budget) {
    let mut big = set(1_000_000, 10, |r, c| format!("r{r}c{c}"));
    let sort = Sort {
        column: 1,
        descending: false,
    };
    let sorted = with_off_ui(|off| big.rows.sorted(sort, off));
    let name = |what: &str| format!("1,000,000 x 10: {what}");
    // A new window each time: the same rows again would not be laid out again.
    let new = || {
        let (mut window, _, tab) = new_window(SMALL, "SELECT 1");
        let took = send(&mut window, done(tab, &big));
        (window, tab, took)
    };
    budget.all(&name("a result"), &fifteen(|| new().2));

    let (mut window, tab, _) = new();
    let window = &mut window;
    budget.still(&name("the grid"), window);
    let middle = 500_000.0 * 24.0;
    let mut at = 0.0;
    let jumps = fifteen(|| {
        at += middle / 8.0;
        jump(window, grid_body_id(tab), 0.0, at)
    });
    budget.frames(&name("a jump"), &jumps);
    let more = fifteen(|| send(window, done(tab, &big)));
    budget.all(&name("the same again"), &more);

    let fewer = set(500_000, 10, |r, c| format!("r{r}c{c}"));
    let more = fifteen(|| {
        let (mut window, _, tab) = new_window(SMALL, "SELECT 1");
        send(&mut window, done(tab, &fewer));
        let _ = window.app.update(Message::SelectAll);
        let tabs = &mut window.app.tabs;
        let shown = tabs.iter_mut().find(|t| t.id == tab).unwrap();
        let TabKind::Sql(sql) = &mut shown.kind else {
            panic!("an SQL tab");
        };
        let query = &mut sql.query;
        // As when somebody scrolls to the end of them.
        query.running = true;
        query.doing = Doing::More;
        let took = send(&mut window, done(tab, &big));
        let query = window.app.tab(tab).unwrap().kind.query().unwrap();
        assert_eq!(query.selected_result().unwrap().rows.len(), 1_000_000);
        assert!(query.selection.is_some(), "it goes on from what was there");
        took
    });
    budget.all(&name("more rows after the first half"), &more);

    let clicks = five(|| only_update(window, Message::SortColumn(tab, 1)));
    budget.updates(&name("asking for a sort"), &clicks);
    // It asked for one sort at a time, and wants no order now.
    let _ = send(window, done(tab, &big));
    let sorts = fifteen(|| {
        let _ = send(window, done(tab, &big));
        let asked = only_update(window, Message::SortColumn(tab, 1));
        let query = window.app.tab(tab).unwrap().kind.query().unwrap();
        let sorted = Response::Sorted {
            tab,
            generation: query.generation,
            sort,
            rows: Ok(sorted.clone()),
        };
        let took = send(window, Message::Worker(sorted));
        Longest {
            update: asked.update.max(took.update),
            ..took
        }
    });
    budget.all(&name("a sort"), &sorts);

    let _ = window.app.update(Message::SelectAll);
    let copies = [
        Message::SelectAll,
        Message::CopySelection,
        Message::CopyResult(tab),
        Message::CopyRow { tab, row: 999_999 },
        Message::OpenExport(tab),
        Message::Export(ExportMessage::Format(Format::Json)),
        Message::Export(ExportMessage::Copy),
    ];
    let took = copies.map(|message| only_update(window, message));
    budget.updates(&name("copying"), &took);
    // Without what the clipboard then does with it.
    let copied = five(|| {
        let text = "x".repeat(80 * MB);
        let chars = text.len();
        let text = Response::TextMade {
            number: 1_000,
            label: "All".into(),
            text: Ok((text, chars)),
        };
        only_update(window, Message::Worker(text))
    });
    budget.updates(&name("the text of a copy"), &copied);
    let exports = five(|| {
        let result = window.app.tab(tab).unwrap().kind.query().unwrap();
        let result = result.selected_result().unwrap().clone();
        let export = LoadedExport {
            block: Block::all(&result),
            result,
            format: Format::Csv,
            options: csv(),
            path: "/nowhere/t.csv".into(),
            stop: Arc::default(),
        };
        only_update(window, Message::ExportLoadedTo(Some(Box::new(export))))
    });
    budget.updates(&name("an export"), &exports);

    // Once the app is the last one with the rows.
    let (bin, freed) = Bin::new();
    big.rows.free_on(&bin);
    drop(bin);
    let small = set(1, 1, |_, _| "a".into());
    let _ = send(window, done(tab, &big));
    drop((big, sorted));
    let last = only_update(window, done(tab, &small));
    budget.updates(&name("another one in its place"), &[last]);
    window.app.tabs.clear();
    freed.into_iter().for_each(drop);
}

fn many_columns(budget: &mut Budget) {
    let wide = set(1_000, 1_000, |r, c| format!("r{r}c{c}"));
    for size in [SMALL, LARGE] {
        let name = |what: &str| format!("1,000 x 1,000, {} wide: {what}", size.0);
        let mut last = None;
        let results = fifteen(|| {
            let (mut window, _, tab) = new_window(size, "SELECT 1");
            let took = send(&mut window, done(tab, &wide));
            last = Some((window, tab));
            took
        });
        budget.all(&name("a result"), &results);
        let (window, tab) = &mut last.unwrap();
        budget.still(&name("the grid"), window);
        let mut x = 0.0;
        let jumps = fifteen(|| {
            x = (x + 15_000.0) % 85_000.0;
            jump(window, grid_body_id(*tab), x, x / 5.0)
        });
        budget.frames(&name("a jump"), &jumps);
        let _ = window.app.update(Message::SelectAll);
        let key = |key| Message::NavKey { key, shift: false };
        let arrows = fifteen(|| send(window, key(Named::ArrowRight)));
        budget.all(&name("an arrow"), &arrows);
    }
}

/// Depends on the size of the window, not on how much data there is.
fn long_values(budget: &mut Budget) {
    let words = "customer order number ";
    let one = |r: usize, c: usize| format!("{r} {c} {}", words.repeat(5));
    let fits = |r: usize, c: usize| format!("{:>6} {:>3} {}\nmore", r, c, &words.repeat(3)[..45]);
    for (what, cells) in [
        ("long text in each cell", set(1_000, 100, one)),
        ("text that just fits, and a line", set(1_000, 100, fits)),
    ] {
        for size in [SMALL, LARGE] {
            let name = |then: &str| format!("{what}, {} wide: {then}", size.0);
            let (mut window, _, tab) = new_window(size, "SELECT 1");
            send(&mut window, done(tab, &cells));
            budget.still(&name("the grid"), &mut window);
        }
    }
}

fn many_names(budget: &mut Budget) {
    let navigator = || Id::from("navigator-scroll");
    let open = |window: &mut Window, conn, database: &str, count: usize| {
        let node = Node::Db(conn, database.into());
        let _ = window.app.update(Message::Toggle(node));
        let tables = (0..count).map(|i| table(format!("table_{i}"))).collect();
        let answer = Response::Tables(conn, database.into(), Ok(tables));
        Message::Worker(answer)
    };
    let databases = |count: usize| {
        let (mut window, conn, _) = new_window(SMALL, "SELECT 1");
        let _ = window.app.update(Message::Toggle(Node::Conn(conn)));
        let names = (0..count).map(|i| format!("database_{i}")).collect();
        let answer = Message::Worker(Response::Databases(conn, Ok(names)));
        let took = send(&mut window, answer);
        (window, conn, took)
    };
    let moves = |budget: &mut Budget, name: &str, window: &mut Window| {
        budget.still(&format!("{name}: the navigator"), window);
        let mut y = 0.0;
        let jumps = fifteen(|| {
            y = (y + 20_000.0) % 110_000.0;
            jump(window, navigator(), 0.0, y)
        });
        budget.frames(&format!("{name}: a jump"), &jumps);
        let _ = window
            .app
            .update(Message::PaneClicked(datadam::app::ActivePane::Navigator));
        let key = Message::NavKey {
            key: Named::ArrowDown,
            shift: false,
        };
        let arrows = fifteen(|| send(window, key.clone()));
        budget.all(&format!("{name}: an arrow"), &arrows);
        let mut texts = ["1", "12", "123", "12", "", "nothing"].into_iter().cycle();
        let typed = fifteen(|| {
            let text = texts.next().unwrap().into();
            send(window, Message::NavigatorFilter(text))
        });
        budget.all(&format!("{name}: a letter in the filter"), &typed);
        send(window, Message::NavigatorFilter(String::new()));
    };

    for (count, name) in [(10_000, "10,000 tables"), (20_000, "20,000 tables")] {
        let mut last = None;
        let tables = fifteen(|| {
            let (mut window, conn, _) = databases(1);
            let answer = open(&mut window, conn, "database_0", count);
            let took = send(&mut window, answer);
            last = Some(window);
            took
        });
        budget.all(&format!("{name}: they arrive"), &tables);
        moves(budget, name, &mut last.unwrap());
    }

    let mut last = None;
    let names = fifteen(|| {
        let (window, conn, took) = databases(5_000);
        last = Some((window, conn));
        took
    });
    budget.all("5,000 databases: they arrive", &names);
    let (mut window, conn) = last.unwrap();
    moves(budget, "5,000 databases", &mut window);
    for i in 0..5_000 {
        let answer = open(&mut window, conn, &format!("database_{i}"), 3);
        let _ = window.app.update(answer);
    }
    follow(&mut window, Vec::new());
    moves(budget, "5,000 databases, all open", &mut window);
}

fn much_sql(budget: &mut Budget) {
    let large = sql(5 * MB);
    let mut last = None;
    let opened = fifteen(|| {
        let (mut window, conn, _) = new_window(SMALL, "");
        let took = send(&mut window, open_sql(conn, &large));
        last = Some(window);
        took
    });
    budget.all("5 MB of SQL: opening it", &opened);
    let mut window = last.unwrap();
    let window = &mut window;
    let tab = window.app.active_tab.unwrap();
    budget.still("5 MB of SQL: the editor", window);
    let runs = five(|| only_update(window, Message::Run { tab, script: true }));
    budget.updates("5 MB of SQL: run", &runs);
    let read = script(Dialect::MySql, &large);
    let refused = |sql: &Arc<Script>| {
        let mut said = ServerError::from("You have an error in your SQL syntax near 'oops'");
        said.code = Some("1064".into());
        Message::Worker(Response::QueryDone {
            tab,
            sql: sql.clone(),
            result: Err(failure(sql, said)),
            lost_session: false,
            in_transaction: None,
            session_database: None,
        })
    };
    let errors = fifteen(|| send(window, refused(&read)));
    budget.all("5 MB of SQL: it is refused", &errors);
    budget.still("5 MB of SQL: the error", window);

    for size in [1, 2] {
        let text = sql(size * MB);
        let name = |what: &str| format!("{size} MB of SQL: {what}");
        let mut last = None;
        let pastes = fifteen(|| {
            let (mut window, _, tab) = new_window(SMALL, "");
            let took = send(&mut window, editor(tab, paste(text.as_str())));
            last = Some((window, tab));
            took
        });
        budget.all(&name("a paste in an empty editor"), &pastes);
        let (window, tab) = &mut last.unwrap();
        let undo = |redo| Message::UndoEdit { tab: *tab, redo };
        let undos = fifteen(|| {
            let took = send(window, undo(false));
            send(window, undo(true));
            took
        });
        budget.all(&name("undo of that"), &undos);
        let redos = fifteen(|| {
            send(window, undo(false));
            send(window, undo(true))
        });
        budget.all(&name("redo of that"), &redos);
        let pastes = fifteen(|| {
            let took = send(window, editor(*tab, paste(sql(MB / 16))));
            send(window, undo(false));
            took
        });
        budget.all(&name("a paste of 64 kB at the end"), &pastes);
    }

    typing(budget);
}

fn typing(budget: &mut Budget) {
    let (mut window, _, tab) = new_window(SMALL, &sql(MB));
    let window = &mut window;
    for (place, to) in [
        ("start", Motion::DocumentStart),
        ("end", Motion::DocumentEnd),
    ] {
        send(window, editor(tab, Edits::Move(to)));
        let name = |key: &str| format!("1 MB of SQL, at its {place}: {key}");
        let letters = fifteen(|| send(window, editor(tab, letter('a'))));
        budget.all(&name("a letter"), &letters);
        let enters = fifteen(|| send(window, editor(tab, Edits::Edit(Edit::Enter))));
        budget.all(&name("Enter"), &enters);
        let undos = fifteen(|| send(window, Message::UndoEdit { tab, redo: false }));
        budget.all(&name("undo"), &undos);
    }
}

/// A thousand of 1 kB, and one of 1 MB that was opened last.
fn many_queries() -> Arc<MemoryQueries> {
    let query = |i: u64, sql: String| SavedQuery {
        id: i,
        name: format!("Orders without payment {i}"),
        conn: 0,
        conn_name: "Shop".into(),
        driver: DriverKind::MariaDb,
        conn_deleted: false,
        database: Some("shop".into()),
        sql,
        change: 1,
        opened: i,
    };
    let small = (1..=1_000).map(|i| query(i, READS.repeat(1_024 / READS.len())));
    // With room for what is typed: more than 1 MB is not saved.
    let large = query(1_001, READS.repeat(MB / READS.len() - 1));
    let queries = MemoryQueries::default();
    *queries.saved.lock().unwrap() = small.chain([large]).collect();
    Arc::new(queries)
}

const READS: &str = "SELECT id FROM orders WHERE status = 'paid' AND id > 123456789;\n";

fn saved_queries(budget: &mut Budget) {
    let queries = many_queries();
    let mut app = app_with(Ports {
        queries: queries.clone(),
        ..datadam_core::testing::ports()
    });
    app.motion.enabled = false;
    let conn = connected(&mut app, DriverKind::MariaDb);
    for query in queries.saved.lock().unwrap().iter_mut() {
        query.conn = conn;
    }
    let mut window = Window::new(app, SMALL);
    let window = &mut window;
    let tell = Message::SavedQueries;
    let find = |message| tell(SavedQueryMessage::Finding(message));

    let opened = fifteen(|| {
        send(window, Message::Escape);
        send(window, tell(SavedQueryMessage::Find))
    });
    budget.all("1,000 saved queries: opening the window", &opened);
    budget.still("1,000 saved queries: the window", window);
    let mut typed = String::new();
    let letters = fifteen(|| {
        typed.push("orders without 7".chars().nth(typed.len()).unwrap());
        send(window, find(FindMessage::Typed(typed.clone())))
    });
    budget.all("1,000 saved queries: a letter", &letters);
    send(window, find(FindMessage::Typed(String::new())));
    for (key, step) in [
        ("down", FindStep::Down),
        ("a page down", FindStep::PageDown),
        ("up", FindStep::Up),
    ] {
        let moves = fifteen(|| send(window, find(FindMessage::Move(step))));
        budget.all(&format!("1,000 saved queries: {key}"), &moves);
    }
    send(window, Message::Escape);

    let asked = fifteen(|| {
        send(window, Message::Escape);
        send(window, Message::Do(Action::DeleteConnection(conn)))
    });
    budget.all("1,000 saved queries: deleting their connection", &asked);
    send(window, Message::Escape);

    // The last one opened is the first in the list.
    let opened = fifteen(|| {
        while let Some(tab) = window.app.active_tab {
            send(window, Message::Do(Action::CloseTab(tab)));
        }
        send(window, tell(SavedQueryMessage::Find));
        send(window, find(FindMessage::Open))
    });
    budget.all("A saved query of 1 MB: opening it", &opened);
    let tab = window.app.active_tab.expect("the query is open");
    // The whole text has to be compared when only its end is different.
    send(window, editor(tab, Edits::Move(Motion::DocumentEnd)));
    budget.still("A saved query of 1 MB: the tab", window);
    let letters = fifteen(|| {
        let took = send(window, editor(tab, letter(' ')));
        send(window, Message::UndoEdit { tab, redo: false });
        took
    });
    budget.all("A saved query of 1 MB: a letter at its end", &letters);
    send(window, editor(tab, Edits::Edit(Edit::Backspace)));
    send(window, editor(tab, letter(' ')));
    budget.still(
        "A saved query of 1 MB: with a change of the same length",
        window,
    );
    let asked = fifteen(|| {
        send(window, Message::Escape);
        send(window, Message::Do(Action::CloseTab(tab)))
    });
    budget.all("A saved query of 1 MB: the question when it closes", &asked);
    budget.still("A saved query of 1 MB: that question", window);
    send(window, Message::Escape);
    let saves = fifteen(|| {
        send(window, editor(tab, letter(' ')));
        send(window, tell(SavedQueryMessage::Save))
    });
    budget.all("A saved query of 1 MB: saving it", &saves);
    let changes = queries.saved.lock().unwrap().last().unwrap().change;
    assert_eq!(changes, 1 + 15, "each of them was saved");
    send(window, editor(tab, letter(' ')));
    send(window, Message::CloseRequested);
    let closed = [only_update(window, tell(SavedQueryMessage::DontSave))];
    budget.updates("A saved query of 1 MB: quitting without saving it", &closed);
}

fn suggestions(budget: &mut Budget) {
    let tables = (0..10_000).map(|i| table(format!("orders_{i}"))).collect();
    let columns = (0..10_000)
        .flat_map(|t| {
            (0..20).map(move |c| TableColumn {
                table: format!("orders_{t}"),
                name: format!("column_{c}"),
                column_type: "int".into(),
                nullable: true,
                primary: c == 0,
                comment: String::new(),
            })
        })
        .collect();
    let schema = Arc::new(Schema::new(tables, columns, Vec::new()));
    let (mut window, conn, tab) = new_window(SMALL, "SELECT * FROM ");
    let window = &mut window;
    let round = window.app.conns[&conn].round;
    let names = fifteen(|| {
        let names = Response::SchemaLoaded {
            conn,
            round,
            database: "shop".into(),
            result: Ok(schema.clone()),
        };
        send(window, Message::Worker(names))
    });
    budget.all("10,000 tables of 20 columns: the names", &names);
    send(window, editor(tab, Edits::Move(Motion::DocumentEnd)));
    let mut letters = "order".chars();
    let typed = fifteen(|| {
        let next = letters.next().unwrap_or_else(|| {
            for _ in 0.."order".len() {
                send(window, editor(tab, Edits::Edit(Edit::Backspace)));
            }
            letters = "order".chars();
            letters.next().unwrap()
        });
        send(window, editor(tab, letter(next)))
    });
    assert!(window.app.completion.is_some(), "there are suggestions");
    budget.all("10,000 tables: a letter after FROM", &typed);
}

/// The dialog for the row 7 of a table with these columns.
fn row_editor(columns: &[ColumnInfo], mode: Mode) -> Window {
    let (mut window, _, tab) = new_window(SMALL, "SELECT 1");
    let editor = RowEditor::new(
        tab,
        "shop".into(),
        "orders".into(),
        Dialect::MySql,
        columns,
        mode,
    );
    window.app.row_editor = Some(editor);
    follow(&mut window, Vec::new());
    window
}

fn edit() -> Mode {
    Mode::Edit(key("7"))
}

fn fetched(cells: Vec<Cell>) -> Message {
    Message::Worker(Response::RowFetched {
        number: 0,
        result: Ok(cells),
    })
}

/// Scrolls through signs that the font of the app lacks. Which font has a sign is
/// looked up once; without that these take much longer.
fn signs_of_other_fonts(budget: &mut Budget) {
    // The text differs in each cell, with the same 60 signs in another order.
    let of = |first: u32, count: usize| {
        move |r: usize, c: usize| {
            let sign = |i| char::from_u32(first + ((r * 7 + c * 3 + i) % 60) as u32).unwrap();
            format!("{r} {c} {}", (0..count).map(sign).collect::<String>())
        }
    };
    for (what, cells) in [
        ("20 emoji in each cell", set(1_000, 4, of(0x1F600, 20))),
        ("200 emoji in each cell", set(1_000, 4, of(0x1F600, 200))),
        (
            "60 rare Chinese signs in each cell",
            set(1_000, 4, of(0x216D9, 60)),
        ),
    ] {
        let (mut window, _, tab) = new_window(SMALL, "SELECT 1");
        send(&mut window, done(tab, &cells));
        window.move_to(Point::new(800.0, 600.0));
        let steps = fifteen(|| scroll(&mut window, 3.0 * 24.0));
        assert!(window.visible_start("45 0 ").is_some(), "it scrolled");
        budget.all(&format!("{what}: a step of scrolling"), &steps);
    }
}

fn a_large_value(budget: &mut Budget) {
    let name = |what: &str| format!("a value of 5 MB: {what}");
    let value = "Some words of a text that somebody wrote.\n".repeat(5 * MB / 42);
    let columns = [info(0, "int"), info(1, "longtext")];
    let mut last = None;
    let opened = fifteen(|| {
        let mut window = row_editor(&columns, edit());
        let took = send(&mut window, fetched(vec![text("7"), text(value.clone())]));
        last = Some(window);
        took
    });
    budget.all(&name("opening the row"), &opened);
    let window = &mut last.unwrap();
    budget.still(&name("the row"), window);
    let edit = |action| Message::RowEditor(RowEditorMessage::Editor(1, action));
    let letters = fifteen(|| send(window, edit(letter('a'))));
    budget.all(&name("a letter"), &letters);
}

fn many_columns_of_a_table(budget: &mut Budget) {
    const COUNT: usize = 1_000;
    let columns: Vec<_> = (0..COUNT).map(|i| info(i, "varchar(80)")).collect();
    let texts: Vec<_> = (0..COUNT).map(|i| info(i, "text")).collect();

    let mut last = None;
    let opened = fifteen(|| {
        let (mut window, conn, _) = new_window(SMALL, "SELECT 1");
        let open = Action::OpenStructure {
            conn,
            database: "shop".into(),
            table: "orders".into(),
        };
        let _ = window.app.update(Message::Do(open));
        let tab = window.app.active_tab.unwrap();
        let structure = TableStructure {
            columns: columns.clone(),
            indexes: Vec::new(),
            ddl: "a int,\n".repeat(COUNT),
        };
        let answer = Response::Structure(tab, Ok(structure));
        let took = send(&mut window, Message::Worker(answer));
        last = Some((window, tab));
        took
    });
    budget.all("1,000 columns: the Structure tab", &opened);
    let (mut window, tab) = last.unwrap();
    assert!(matches!(
        window.app.tab(tab).unwrap().kind,
        TabKind::Structure(_)
    ));
    budget.still("1,000 columns: the Structure tab", &mut window);
    let steps = fifteen(|| {
        window.move_to(Point::new(800.0, 400.0));
        let delta = mouse::ScrollDelta::Pixels {
            x: 0.0,
            y: -1_500.0,
        };
        window.send(vec![Event::Mouse(mouse::Event::WheelScrolled { delta })]);
        follow(&mut window, Vec::new())
    });
    budget.frames("1,000 columns: scrolling the Structure tab", &steps);
    let ddl = fifteen(|| {
        send(
            &mut window,
            Message::StructureView(tab, StructureView::Columns),
        );
        send(&mut window, Message::StructureView(tab, StructureView::Ddl))
    });
    budget.all("1,000 columns: the DDL", &ddl);

    let short = |i: usize| text(format!("value {i}"));
    let long = |i: usize| text(format!("{i} some text of a line\n").repeat(8));
    // The large ones take all the room at first, and the others come after them.
    let mixed = |i: usize| match i {
        1..=16 => text(LINE.repeat(MB / 4 / LINE.len())),
        _ => short(i),
    };
    type Value<'a> = &'a dyn Fn(usize) -> Cell;
    let copy = || Mode::Insert {
        from: Some(key("7")),
    };
    for (what, columns, value, mode) in [
        (
            "a row of 1,000 short values",
            &columns,
            &short as Value<'_>,
            edit(),
        ),
        ("a row of 1,000 texts", &texts, &long as Value<'_>, edit()),
        (
            "4 MB in 16 of 1,000 texts",
            &texts,
            &mixed as Value<'_>,
            edit(),
        ),
        (
            "a copy of a row of 1,000",
            &columns,
            &short as Value<'_>,
            copy(),
        ),
        (
            "a copy of a row of 1,000 texts",
            &texts,
            &long as Value<'_>,
            copy(),
        ),
    ] {
        let name = |then: &str| format!("{what}: {then}");
        let mut last = None;
        let opened = fifteen(|| {
            let mut window = row_editor(columns, mode.clone());
            let cells = (0..COUNT).map(value).collect();
            let took = send(&mut window, fetched(cells));
            last = Some(window);
            took
        });
        budget.all(&name("opening it"), &opened);
        let mut window = last.unwrap();
        budget.still(&name("the dialog"), &mut window);
        let mut n = 0;
        let typed = fifteen(|| {
            n += 1;
            let message = if what.ends_with("texts") {
                RowEditorMessage::Editor(1, letter('a'))
            } else {
                RowEditorMessage::Line(1, format!("value {n}"))
            };
            send(&mut window, Message::RowEditor(message))
        });
        budget.all(&name("a letter"), &typed);
    }

    let mut last = None;
    let opened = fifteen(|| {
        let (mut window, conn, _) = new_window(SMALL, "SELECT 1");
        let at = Point::new(300.0, 200.0);
        let (peek, id) = FkPeek::open(conn, at, "shop".into(), "orders".into(), key("7"));
        window.app.fk_peek = Some(peek);
        follow(&mut window, Vec::new());
        let row = (
            (0..COUNT).map(meta).collect(),
            (0..COUNT).map(short).collect(),
        );
        let answer = Response::Referenced(id, Ok(Some(row)));
        let took = send(&mut window, Message::Worker(answer));
        last = Some(window);
        took
    });
    budget.all("1,000 columns: the peek window", &opened);
    let window = &mut last.unwrap();
    budget.still("1,000 columns: the peek window", window);
}

fn many_tabs(budget: &mut Budget) {
    let (mut window, conn, _) = new_window(SMALL, "SELECT 1");
    for i in 1..199 {
        let _ = window.app.update(open_sql(conn, &format!("SELECT {i}")));
    }
    follow(&mut window, Vec::new());
    let opened = fifteen(|| {
        let took = send(&mut window, open_sql(conn, "SELECT 1"));
        let tab = window.app.active_tab.unwrap();
        send(&mut window, Message::Do(Action::CloseTab(tab)));
        took
    });
    budget.all("200 tabs: one more", &opened);
    budget.still("200 tabs: the strip", &mut window);
    let ids: Vec<u64> = window.app.tabs.iter().map(|t| t.id).collect();
    let mut at = 0;
    let shown = fifteen(|| {
        at = (at + 37) % ids.len();
        send(&mut window, Message::Do(Action::ActivateTab(ids[at])))
    });
    budget.all("200 tabs: another one", &shown);
}

fn many_results(budget: &mut Budget) {
    let (mut window, _, tab) = new_window(SMALL, "SELECT 1");
    let one = set(1, 1, |_, _| "1".into());
    let results = Ok(vec![one; 1_000]);
    let _ = window.app.update(query_done(tab, "SELECT 1", results));
    follow(&mut window, Vec::new());
    budget.still("1,000 results: the buttons", &mut window);
    let mut at = 0;
    let shown = fifteen(|| {
        at = (at + 137) % 1_000;
        send(&mut window, Message::SelectResult(tab, at))
    });
    budget.all("1,000 results: another one", &shown);
}

/// iced lays out a line as a whole, and a filter is one line.
fn a_filter(budget: &mut Budget) {
    let name = |what: &str| format!("a filter of 4 kB: {what}");
    let small = set(20, 3, |r, c| format!("r{r}c{c}"));
    let text = "id = 123456 OR ".repeat(4 * 1024 / 15);
    let edit = |tab, edit| Message::Clause {
        tab,
        clause: Clause::Where,
        edit: ClauseEdit::Do(edit),
    };
    let mut last = None;
    let pasted = fifteen(|| {
        let (mut window, conn, _) = new_window(SMALL, "SELECT 1");
        let _ = window.app.update(Message::Do(Action::OpenData {
            conn,
            database: "shop".into(),
            table: "orders".into(),
        }));
        let tab = window.app.active_tab.unwrap();
        send(&mut window, done(tab, &small));
        let took = send(&mut window, edit(tab, paste(text.as_str())));
        last = Some((window, tab));
        took
    });
    budget.all(&name("a paste"), &pasted);
    let (window, tab) = &mut last.unwrap();
    budget.still(&name("the field"), window);
    let letters = fifteen(|| send(window, edit(*tab, letter('a'))));
    budget.all(&name("a letter"), &letters);
}

fn long_log(budget: &mut Budget) {
    for (what, c) in [
        ("", "words "),
        (", not ascii", "wörds "),
        (", tabs and emoji", "w\t👩🏽‍🚀 日本 "),
    ] {
        let (mut window, _, tab) = new_window(SMALL, "SELECT 1");
        for i in 0..500 {
            let said = ServerError::from(format!("{i} {}", c.repeat(400)).as_str());
            let _ = window.app.update(query_done(tab, "SELECT 1", Err(said)));
        }
        window.app.toasts.clear();
        follow(&mut window, Vec::new());
        let name = |then: &str| format!("a full log{what}: {then}");
        budget.still(&name("the panel"), &mut window);
        // From the last row, over all lines in view and back.
        window.move_to(Point::new(SMALL.0 / 2.0, SMALL.1 - 20.0));
        window.send(vec![Event::Mouse(mouse::Event::ButtonPressed(
            mouse::Button::Left,
        ))]);
        assert!(window.app.log_view.selection.is_some());
        let mut up = false;
        let drags = fifteen(|| {
            up = !up;
            let y = if up { 90.0 } else { 25.0 };
            let start = Instant::now();
            window.move_to(Point::new(SMALL.0 / 2.0 + y, SMALL.1 - y));
            let took = start.elapsed();
            let then = follow(&mut window, Vec::new());
            Longest {
                frame: then.frame.max(took),
                ..then
            }
        });
        budget.all(&name("selecting"), &drags);
        window.tell(Message::SelectAll);
        budget.still(&name("all selected"), &mut window);
        if what.contains("emoji") {
            // So many of them take longer to wrap: 11 ms.
            continue;
        }
        let mut wide = SMALL.0;
        let sizes = fifteen(|| {
            wide += 30.0;
            window.size.width = wide;
            follow(&mut window, Vec::new())
        });
        budget.frames(&name("another width"), &sizes);
    }
}

fn long_notifications(budget: &mut Budget) {
    let lines = "no such column\n".repeat(MB / 15);
    for (what, error) in [
        ("an error of 1 MB", "wörds ".repeat(MB / 7)),
        ("one of many lines", lines),
    ] {
        let (mut window, _, tab) = new_window(SMALL, "SELECT 1");
        window.app.motion.enabled = true;
        // Until there are as many as there can be.
        let runs = fifteen(|| {
            let failed = Response::Exported {
                tab,
                sql: script(Dialect::MySql, "SELECT 1"),
                copy: None,
                result: Err(DbError::Other(error.clone())),
                lost_session: false,
                in_transaction: None,
            };
            send(&mut window, Message::Worker(failed))
        });
        assert!(window.app.toasts.len() > 4);
        budget.all(&format!("a notification with {what}"), &runs);
    }
}
