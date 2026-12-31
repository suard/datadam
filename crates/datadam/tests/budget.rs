//! How long the UI thread takes for a lot of data: 4 ms at most for one `update`
//! and for one frame. A frame is the view, its layout and what the app does with
//! what its widgets say, without drawing the pixels. Only a release build on a
//! quiet computer says something:
//!
//! ```sh
//! cargo test --release -p datadam --test budget -- --ignored --nocapture
//! ```
//!
//! What is printed as "not checked" is in the list of known limits in
//! `ARCHITECTURE.md`. A case that gets too slow has to be made faster: the limit
//! stays.

mod window;

use std::sync::Arc;
use std::time::{Duration, Instant};

use datadam::app::{
    Action, App, Clause, ClauseEdit, Doing, LoadedExport, Message, Node, RelationsMessage, Spot,
    StructureView, TabKind, grid_body_id,
};
use datadam::ui::export_dialog::ExportMessage;
use datadam::ui::fk_peek::FkPeek;
use datadam::ui::row_editor::{Mode, RowEditor, RowEditorMessage};
use datadam::worker::Response;
use datadam_core::domain::export::{Block, Format, Options};
use datadam_core::domain::{
    Bin, Cell, ColumnInfo, ColumnMeta, ConnId, ConnectionConfig, Dialect, DriverKind, ForeignKey,
    IncomingKey, ReferringRows, ResultSet, RowKey, Rows, Schema, Script, ServerError, ServerInfo,
    Sort, TableColumn, TableInfo, TableKind, TableRelations, TableStructure,
};
use datadam_core::ports::Ports;
use datadam_core::testing::{FakeConnector, FakeDatabase, failure, script, with_off_ui};
use datadam_core::usecase::row_graph::{MAX_BLOCKS, Part};
use iced::keyboard::key::Named;
use iced::widget::Id;
use iced::widget::operation::{self, AbsoluteOffset};
use iced::widget::text_editor::{Action as Edits, Edit, Motion};
use iced::{Event, Point, Task, mouse};
use iced_test::futures::futures::StreamExt;
use iced_test::runtime::{Action as Effect, task};
use window::{Window, app_with, wait_for};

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

#[derive(Clone, Copy, PartialEq)]
enum Is {
    Checked,
    /// A known limit: only printed.
    Known,
}
use Is::{Checked, Known};

#[derive(Default)]
struct Budget {
    over: Vec<String>,
}

impl Budget {
    fn line(&mut self, name: &str, what: &str, took: Duration, is: Is) {
        let ms = took.as_secs_f64() * 1_000.0;
        let verdict = match is {
            Known => "not checked",
            Checked if took <= LIMIT => "ok",
            Checked => "TOO LONG",
        };
        println!("{name:<58} {what:<7} {ms:>8.2}  {verdict}");
        if is == Checked && took > LIMIT {
            self.over.push(format!("{name}, {what}: {ms:.2} ms"));
        }
    }

    /// The longest of five updates, and the median of the longest frames.
    fn all(&mut self, name: &str, runs: &[Longest], is: Is) {
        self.updates(name, &runs[..runs.len().min(5)], is);
        self.frames(name, runs, is);
    }

    fn frames(&mut self, name: &str, runs: &[Longest], is: Is) {
        let frame = median(runs.iter().map(|r| r.frame).collect());
        self.line(name, "frame", frame, is);
    }

    /// The updates alone, for what changes nothing that takes long to draw.
    fn updates(&mut self, name: &str, runs: &[Longest], is: Is) {
        let update = runs.iter().map(|r| r.update).max().unwrap();
        self.line(name, "update", update, is);
    }

    /// A frame in which nothing changes.
    fn still(&mut self, name: &str, window: &mut Window, is: Is) {
        let took = (0..15).map(|_| redraw(window)).collect();
        self.line(name, "still", median(took), is);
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

// --- What there is ------------------------------------------------------------

fn text(value: impl Into<String>) -> Cell {
    Cell::Text(value.into())
}

fn app_on(ports: Ports) -> (App, ConnId) {
    let mut app = app_with(ports);
    app.motion.enabled = false;
    let mut c = ConnectionConfig::new(DriverKind::MySql);
    c.name = "Shop".into();
    c.password = "secret".into();
    let conn = c.id;
    app.config.upsert(c);
    (app, conn)
}

/// A window with an SQL tab on a connection.
fn new_window(size: (f32, f32), sql: &str) -> (Window, ConnId, u64) {
    let (mut app, conn) = app_on(datadam_core::testing::ports());
    let info = ServerInfo {
        version: "8.4".into(),
        flavor: DriverKind::MySql,
    };
    let _ = app.update(Message::Worker(Response::Connected(conn, Ok(info))));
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
    ColumnMeta {
        name: format!("column_{i}"),
        type_name: "VAR_STRING".into(),
        origin: None,
    }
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
    Message::Worker(Response::QueryDone {
        tab,
        sql: script(Dialect::MySql, "SELECT 1"),
        result: Ok(vec![set.clone()].into()),
        lost_session: false,
        in_transaction: None,
        session_database: None,
    })
}

fn editor(tab: u64, action: Edits) -> Message {
    Message::Editor(tab, action)
}

fn paste(text: &str) -> Edits {
    Edits::Edit(Edit::Paste(Arc::new(text.into())))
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
    let budget = &mut Budget::default();
    many_rows(budget);
    many_columns(budget);
    long_values(budget);
    many_names(budget);
    much_sql(budget);
    suggestions(budget);
    a_large_value(budget);
    many_columns_of_a_table(budget);
    many_blocks(budget);
    many_tabs(budget);
    long_filters(budget);
    long_log(budget);
    one_long_line(budget);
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
    budget.all(&name("a result"), &fifteen(|| new().2), Checked);

    let (mut window, tab, _) = new();
    let window = &mut window;
    budget.still(&name("the grid"), window, Checked);
    let middle = 500_000.0 * 24.0;
    let mut at = 0.0;
    let jumps = fifteen(|| {
        at += middle / 8.0;
        jump(window, grid_body_id(tab), 0.0, at)
    });
    budget.frames(&name("a jump"), &jumps, Checked);
    let more = fifteen(|| send(window, done(tab, &big)));
    budget.all(&name("the same again"), &more, Checked);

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
    budget.all(&name("more rows after the first half"), &more, Checked);

    let clicks = five(|| only_update(window, Message::SortColumn(tab, 1)));
    budget.updates(&name("asking for a sort"), &clicks, Checked);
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
    budget.all(&name("a sort"), &sorts, Checked);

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
    budget.updates(&name("copying"), &took, Checked);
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
    budget.updates(&name("the text of a copy"), &copied, Checked);
    let exports = five(|| {
        let result = window.app.tab(tab).unwrap().kind.query().unwrap();
        let result = result.selected_result().unwrap().clone();
        let export = LoadedExport {
            block: Block::all(&result),
            result,
            format: Format::Csv,
            options: Options {
                dialect: Dialect::MySql,
                header: true,
                table: "t".into(),
                null: "",
            },
            path: "/nowhere/t.csv".into(),
        };
        only_update(window, Message::ExportLoadedTo(Some(Box::new(export))))
    });
    budget.updates(&name("an export"), &exports, Checked);

    // Once the app is the last one with the rows.
    let (bin, freed) = Bin::new();
    big.rows.free_on(&bin);
    drop(bin);
    let small = set(1, 1, |_, _| "a".into());
    let _ = send(window, done(tab, &big));
    drop((big, sorted));
    let last = only_update(window, done(tab, &small));
    budget.updates(&name("another one in its place"), &[last], Checked);
    window.app.tabs.clear();
    freed.into_iter().for_each(drop);
}

fn many_columns(budget: &mut Budget) {
    let wide = set(1_000, 1_000, |r, c| format!("r{r}c{c}"));
    for (size, is) in [(SMALL, Checked), (LARGE, Checked)] {
        let name = |what: &str| format!("1,000 x 1,000, {} wide: {what}", size.0);
        let mut last = None;
        let results = fifteen(|| {
            let (mut window, _, tab) = new_window(size, "SELECT 1");
            let took = send(&mut window, done(tab, &wide));
            last = Some((window, tab));
            took
        });
        budget.all(&name("a result"), &results, is);
        let (window, tab) = &mut last.unwrap();
        budget.still(&name("the grid"), window, is);
        let mut x = 0.0;
        let jumps = fifteen(|| {
            x = (x + 15_000.0) % 85_000.0;
            jump(window, grid_body_id(*tab), x, x / 5.0)
        });
        budget.frames(&name("a jump"), &jumps, is);
        let _ = window.app.update(Message::SelectAll);
        let key = |key| Message::NavKey { key, shift: false };
        let arrows = fifteen(|| send(window, key(Named::ArrowRight)));
        budget.all(&name("an arrow"), &arrows, is);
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
            let mut last = None;
            let results = fifteen(|| {
                let (mut window, _, tab) = new_window(size, "SELECT 1");
                let took = send(&mut window, done(tab, &cells));
                last = Some((window, tab));
                took
            });
            budget.frames(&name("a result"), &results, Known);
            let (window, tab) = &mut last.unwrap();
            budget.still(&name("the grid"), window, Checked);
            let mut y = 0.0;
            let jumps = fifteen(|| {
                y = (y + 4_000.0) % 23_000.0;
                jump(window, grid_body_id(*tab), 5_000.0, y)
            });
            budget.frames(&name("a jump"), &jumps, Known);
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
        budget.still(&format!("{name}: the navigator"), window, Checked);
        let mut y = 0.0;
        let jumps = fifteen(|| {
            y = (y + 20_000.0) % 110_000.0;
            jump(window, navigator(), 0.0, y)
        });
        budget.frames(&format!("{name}: a jump"), &jumps, Checked);
        let _ = window
            .app
            .update(Message::PaneClicked(datadam::app::ActivePane::Navigator));
        let key = Message::NavKey {
            key: Named::ArrowDown,
            shift: false,
        };
        let arrows = fifteen(|| send(window, key.clone()));
        budget.all(&format!("{name}: an arrow"), &arrows, Checked);
    };

    let mut last = None;
    let tables = fifteen(|| {
        let (mut window, conn, _) = databases(1);
        let answer = open(&mut window, conn, "database_0", 10_000);
        let took = send(&mut window, answer);
        last = Some(window);
        took
    });
    budget.all("10,000 tables: they arrive", &tables, Checked);
    moves(budget, "10,000 tables", &mut last.unwrap());

    let mut last = None;
    let names = fifteen(|| {
        let (window, conn, took) = databases(5_000);
        last = Some((window, conn));
        took
    });
    budget.all("5,000 databases: they arrive", &names, Checked);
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
    budget.all("5 MB of SQL: opening it", &opened, Checked);
    let mut window = last.unwrap();
    let window = &mut window;
    let tab = window.app.active_tab.unwrap();
    budget.still("5 MB of SQL: the editor", window, Checked);
    let runs = five(|| only_update(window, Message::Run { tab, script: true }));
    budget.updates("5 MB of SQL: run", &runs, Checked);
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
    budget.all("5 MB of SQL: it is refused", &errors, Checked);
    budget.still("5 MB of SQL: the error", window, Checked);

    for (size, is) in [
        (1, Checked),
        (2, Checked),
        (3, Known),
        (4, Known),
        (5, Known),
    ] {
        let text = sql(size * MB);
        let name = |what: &str| format!("{size} MB of SQL: {what}");
        let mut last = None;
        let pastes = fifteen(|| {
            let (mut window, _, tab) = new_window(SMALL, "");
            let took = send(&mut window, editor(tab, paste(&text)));
            last = Some((window, tab));
            took
        });
        budget.all(&name("a paste in an empty editor"), &pastes, is);
        let (window, tab) = &mut last.unwrap();
        let undo = |redo| Message::UndoEdit { tab: *tab, redo };
        let undos = fifteen(|| {
            let took = send(window, undo(false));
            send(window, undo(true));
            took
        });
        budget.all(&name("undo of that"), &undos, is);
        let redos = fifteen(|| {
            send(window, undo(false));
            send(window, undo(true))
        });
        budget.all(&name("redo of that"), &redos, is);
        let pastes = fifteen(|| {
            let took = send(window, editor(*tab, paste(&sql(MB / 16))));
            send(window, undo(false));
            took
        });
        budget.all(&name("a paste of 64 kB at the end"), &pastes, is);
        let pastes = fifteen(|| {
            let took = send(window, editor(*tab, paste(&sql(MB / 4))));
            send(window, undo(false));
            took
        });
        budget.all(&name("a paste of 256 kB at the end"), &pastes, Known);
    }

    let statement = format!(
        "INSERT INTO t VALUES {}(1);",
        "(1, 'some text'),\n".repeat(MB / 18)
    );
    typing(budget, "1 MB of SQL", &sql(MB), Checked);
    typing(budget, "5 MB of SQL", &large, Known);
    typing(budget, "one statement of 1 MB", &statement, Known);
}

fn typing(budget: &mut Budget, what: &str, text: &str, is: Is) {
    let (mut window, _, tab) = new_window(SMALL, text);
    let window = &mut window;
    for (place, to) in [
        ("start", Motion::DocumentStart),
        ("end", Motion::DocumentEnd),
    ] {
        send(window, editor(tab, Edits::Move(to)));
        let name = |key: &str| format!("{what}, at its {place}: {key}");
        let letters = fifteen(|| send(window, editor(tab, letter('a'))));
        budget.all(&name("a letter"), &letters, is);
        let enters = fifteen(|| send(window, editor(tab, Edits::Edit(Edit::Enter))));
        budget.all(&name("Enter"), &enters, is);
        let undos = fifteen(|| send(window, Message::UndoEdit { tab, redo: false }));
        budget.all(&name("undo"), &undos, is);
    }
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
    budget.all("10,000 tables of 20 columns: the names", &names, Checked);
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
    budget.all("10,000 tables: a letter after FROM", &typed, Checked);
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

fn a_large_value(budget: &mut Budget) {
    // At 131,072 lines the editor moves its list of lines to more memory: 2.5 ms, or 8
    // when that memory is new.
    for (mb, is) in [(5, Checked), (10, Known)] {
        let name = |what: &str| format!("a value of {mb} MB: {what}");
        let value = "Some words of a text that somebody wrote.\n".repeat(mb * MB / 42);
        let columns = [info(0, "int"), info(1, "longtext")];
        let mut last = None;
        let opened = fifteen(|| {
            let mut window = row_editor(&columns, edit());
            let took = send(&mut window, fetched(vec![text("7"), text(value.clone())]));
            last = Some(window);
            took
        });
        budget.all(&name("opening the row"), &opened, is);
        let mut window = last.unwrap();
        let window = &mut window;
        budget.still(&name("the row"), window, Checked);
        let edit = |action| Message::RowEditor(RowEditorMessage::Editor(1, action));
        let letters = fifteen(|| send(window, edit(letter('a'))));
        budget.all(&name("a letter"), &letters, Checked);
        let save = send(window, Message::RowEditor(RowEditorMessage::Save));
        budget.all(&name("Save"), &[save], Known);
    }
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
    budget.all("1,000 columns: the Structure tab", &opened, Checked);
    let (mut window, tab) = last.unwrap();
    assert!(matches!(
        window.app.tab(tab).unwrap().kind,
        TabKind::Structure(_)
    ));
    budget.still("1,000 columns: the Structure tab", &mut window, Checked);
    let steps = fifteen(|| {
        window.move_to(Point::new(800.0, 400.0));
        let delta = mouse::ScrollDelta::Pixels {
            x: 0.0,
            y: -1_500.0,
        };
        window.send(vec![Event::Mouse(mouse::Event::WheelScrolled { delta })]);
        follow(&mut window, Vec::new())
    });
    budget.frames(
        "1,000 columns: scrolling the Structure tab",
        &steps,
        Checked,
    );
    let ddl = fifteen(|| {
        send(
            &mut window,
            Message::StructureView(tab, StructureView::Columns),
        );
        send(&mut window, Message::StructureView(tab, StructureView::Ddl))
    });
    budget.all("1,000 columns: the DDL", &ddl, Checked);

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
        budget.all(&name("opening it"), &opened, Checked);
        let mut window = last.unwrap();
        budget.still(&name("the dialog"), &mut window, Checked);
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
        budget.all(&name("a letter"), &typed, Checked);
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
    budget.all("1,000 columns: the peek window", &opened, Checked);
    let window = &mut last.unwrap();
    budget.still("1,000 columns: the peek window", window, Checked);
}

/// An order with 50 lines, each of which leads to the rows of 20 other tables.
fn many_blocks(budget: &mut Budget) {
    let mut server = FakeDatabase::with_flavor(DriverKind::MySql);
    server.result = set(1, 8, |_, c| format!("{c}"));
    let key = |table: &str, column: usize, to: &str| ForeignKey {
        name: format!("fk_{column}"),
        table: table.into(),
        columns: vec![format!("column_{column}")],
        ref_database: "shop".into(),
        ref_table: to.into(),
        ref_columns: vec!["column_0".into()],
    };
    let of = |outgoing, incoming| TableRelations {
        primary_key: vec!["column_0".into()],
        outgoing,
        incoming,
    };
    {
        let mut relations = server.relations.lock().unwrap();
        let lines = IncomingKey {
            database: "shop".into(),
            key: key("lines", 1, "orders"),
        };
        relations.insert("shop.orders".into(), Ok(of(Vec::new(), vec![lines])));
        let out = (0..20).map(|i| key("lines", i + 2, &format!("table_{i}")));
        relations.insert("shop.lines".into(), Ok(of(out.collect(), Vec::new())));
        // The order of a line, its number, and a row in each of the tables.
        let line = |n: usize| {
            (0..22).map(move |c| match c {
                0 => text(n.to_string()),
                1 => text("0"),
                _ => text((n * 100 + c).to_string()),
            })
        };
        let rows = ReferringRows {
            columns: (0..22).map(meta).collect(),
            rows: (1..=50).map(|n| line(n).collect()).collect(),
            truncated: false,
        };
        let mut referring = server.referring.lock().unwrap();
        referring.insert("shop.lines: column_1 = 0".into(), Ok(rows));
        let row = |id: usize| -> Vec<_> { (0..8).map(|c| text((id + c).to_string())).collect() };
        let row = |id| Ok(Some(((0..8).map(meta).collect(), row(id))));
        let mut referenced = server.referenced.lock().unwrap();
        referenced.insert("shop.orders: column_0 = 0".into(), row(0));
        for i in 0..20 {
            relations.insert(format!("shop.table_{i}"), Ok(of(Vec::new(), Vec::new())));
            for n in 1..=50 {
                let id = n * 100 + i + 2;
                referenced.insert(format!("shop.table_{i}: column_0 = {id}"), row(id));
            }
        }
    }
    let (app, conn) = app_on(Ports {
        connector: Arc::new(FakeConnector::to(Arc::new(server))),
        ..datadam_core::testing::ports()
    });
    let mut window = Window::new(app, SMALL);
    let window = &mut window;
    send(
        window,
        Message::Do(Action::OpenData {
            conn,
            database: "shop".into(),
            table: "orders".into(),
        }),
    );
    let grid = window.app.active_tab.unwrap();
    send(window, Message::Do(Action::ShowRelations(grid, 0)));
    let tab = window.app.active_tab.unwrap();
    let blocks = |window: &Window| -> Vec<_> {
        let TabKind::Relations(relations) = &window.app.tab(tab).unwrap().kind else {
            panic!("a drawing");
        };
        let blocks = relations.graph.blocks();
        blocks.iter().map(|block| block.id).collect()
    };
    let press = |block, spot| Message::Relations(tab, RelationsMessage::Press(block, spot));
    let list = blocks(window)[1];
    send(window, press(list, Spot::Part(Part::ShowMore)));
    let mut arrive = Vec::new();
    for line in 0..10 {
        arrive.push(send(window, press(list, Spot::Part(Part::Line(line)))));
    }
    let first = blocks(window)[0];
    assert_eq!(blocks(window).len(), MAX_BLOCKS);
    budget.all("related rows, 200 blocks: they arrive", &arrive[7..], Known);
    budget.still("related rows, 200 blocks: the drawing", window, Known);
    let clicks = fifteen(|| send(window, press(first, Spot::Block)));
    budget.all("related rows, 200 blocks: a click", &clicks, Known);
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
    budget.all("200 tabs: one more", &opened, Checked);
    budget.still("200 tabs: the strip", &mut window, Checked);
    let ids: Vec<u64> = window.app.tabs.iter().map(|t| t.id).collect();
    let mut at = 0;
    let shown = fifteen(|| {
        at = (at + 37) % ids.len();
        send(&mut window, Message::Do(Action::ActivateTab(ids[at])))
    });
    budget.all("200 tabs: another one", &shown, Checked);
}

fn long_filters(budget: &mut Budget) {
    a_filter(budget, 4, Checked);
    a_filter(budget, 8, Known);
}

fn a_filter(budget: &mut Budget, kb: usize, is: Is) {
    let name = |what: &str| format!("a filter of {kb} kB: {what}");
    let small = set(20, 3, |r, c| format!("r{r}c{c}"));
    let text = "id = 123456 OR ".repeat(kb * 1024 / 15);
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
        let took = send(&mut window, edit(tab, paste(&text)));
        last = Some((window, tab));
        took
    });
    budget.all(&name("a paste"), &pasted, is);
    let (window, tab) = &mut last.unwrap();
    budget.still(&name("the field"), window, is);
    let letters = fifteen(|| send(window, edit(*tab, letter('a'))));
    budget.all(&name("a letter"), &letters, is);
}

fn long_log(budget: &mut Budget) {
    for (what, c, is) in [
        ("", "words ", Checked),
        (", not ascii", "wörds ", Checked),
        // The characters are not all as wide, so that each has to be looked up.
        (", in Japanese", "日本語 の ", Known),
    ] {
        let (mut window, _, tab) = new_window(SMALL, "SELECT 1");
        let read = script(Dialect::MySql, "SELECT 1");
        for i in 0..500 {
            let said = ServerError::from(format!("{i} {}", c.repeat(400)).as_str());
            let _ = window.app.update(Message::Worker(Response::QueryDone {
                tab,
                sql: read.clone(),
                result: Err(failure(&read, said)),
                lost_session: false,
                in_transaction: None,
                session_database: None,
            }));
        }
        window.app.toasts.clear();
        follow(&mut window, Vec::new());
        let name = |then: &str| format!("a full log{what}: {then}");
        budget.still(&name("the panel"), &mut window, Checked);
        let mut wide = SMALL.0;
        let sizes = fifteen(|| {
            wide += 30.0;
            window.size.width = wide;
            follow(&mut window, Vec::new())
        });
        budget.frames(&name("another width"), &sizes, is);
    }
}

/// iced lays out a line as a whole. These come last: once a line of 1 MB was laid out,
/// each text that is new on the screen takes 0.1 ms longer, until Datadam stops.
fn one_long_line(budget: &mut Budget) {
    a_filter(budget, 60, Known);
    let line = "x".repeat(MB);
    let mut window = row_editor(&[info(0, "int"), info(1, "longtext")], edit());
    let took = send(&mut window, fetched(vec![text("7"), text(line)]));
    budget.all("a value of 1 MB on one line: opening", &[took], Known);

    typing(
        budget,
        "1 MB on one line",
        &LINE.trim().repeat(MB / LINE.len()),
        Known,
    );
}
