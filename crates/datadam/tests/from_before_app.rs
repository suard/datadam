//! Whether the rows of a table belong to what the fields above them say.

mod window;

use std::sync::Arc;
use std::time::Duration;

use datadam::app::{Action, Clause, ClauseEdit, DataTab, Message};
use datadam::ui::connection_dialog::DialogMessage;
use datadam::ui::export_dialog::ExportMessage;
use datadam::worker::{Response, TabId};
use datadam_core::domain::{
    Cell, ColumnMeta, ConnectionConfig, Dialect, DriverKind, ResultSet, Rows,
};
use datadam_core::testing::{failure, script};
use iced::keyboard::key::Named;
use iced::widget::pane_grid::{Node, ResizeEvent};
use iced::widget::text_editor::{self, Edit};
use iced::{Rectangle, Size, Theme};
use window::{Window, app_with};

const SIZE: (f32, f32) = (1280.0, 800.0);
const SMALLEST: (f32, f32) = (800.0, 500.0);

const LOADING: &str = "Rows from before, loading…";
const PRESS: &str = "Rows from before, press Enter";
const FIELD: &str = "not applied yet, press Enter";
const LIMIT: &str = "not applied yet";
const NOTES: [&str; 4] = [LOADING, PRESS, FIELD, LIMIT];

fn window(size: (f32, f32)) -> (Window, TabId) {
    let mut app = app_with(datadam_core::testing::ports());
    app.motion.enabled = true;
    let mut c = ConnectionConfig::new(DriverKind::MySql);
    c.name = "Shop".into();
    c.password = "secret".into();
    let conn = c.id;
    app.config.upsert(c);
    let _ = app.update(open(conn, "orders"));
    let tab = app.active_tab.unwrap();
    let mut window = Window::new(app, size);
    assert_eq!(notes(&window), [""; 0], "it just opens");
    answer(&mut window, tab, Ok(rows("old")));
    (window, tab)
}

fn open(conn: u64, table: &str) -> Message {
    Message::Do(Action::OpenData {
        conn,
        database: "shop".into(),
        table: table.into(),
    })
}

fn rows(value: &str) -> ResultSet {
    let column = |i: usize| ColumnMeta {
        name: format!("column {i}"),
        type_name: "text".into(),
        origin: None,
    };
    let row = |r: usize| {
        let cell = |c| Cell::Text(format!("{value} {r} {c}"));
        (0..3).map(cell).collect()
    };
    ResultSet {
        columns: (0..3).map(column).collect(),
        rows: (0..100).map(row).collect::<Vec<_>>().into(),
        ..ResultSet::default()
    }
}

fn answer(window: &mut Window, tab: TabId, result: Result<ResultSet, String>) {
    let sql = script(Dialect::MySql, "SELECT * FROM orders");
    let _ = window.app.update(Message::Worker(Response::QueryDone {
        tab,
        result: result
            .map(|rs| vec![rs].into())
            .map_err(|e| failure(&sql, e)),
        sql,
        lost_session: false,
        in_transaction: None,
        session_database: None,
    }));
}

fn data(window: &Window, tab: TabId) -> &DataTab {
    window.app.data_tab(tab).expect("a data tab")
}

fn write(tab: TabId, clause: Clause, text: &str) -> [Message; 2] {
    let edit = |action| Message::Clause {
        tab,
        clause,
        edit: ClauseEdit::Do(action),
    };
    let paste = Edit::Paste(Arc::new(text.into()));
    [
        edit(text_editor::Action::SelectAll),
        edit(match text {
            "" => text_editor::Action::Edit(Edit::Delete),
            _ => text_editor::Action::Edit(paste),
        }),
    ]
}

fn update(window: &mut Window, messages: impl IntoIterator<Item = Message>) {
    for message in messages {
        let _ = window.app.update(message);
    }
}

fn reload(tab: TabId) -> [Message; 1] {
    [Message::Do(Action::ReloadData(tab))]
}

/// What is said about the rows and the fields.
fn notes(window: &Window) -> Vec<String> {
    let texts = window.texts().into_iter();
    texts.filter(|t| NOTES.contains(&t.as_str())).collect()
}

/// Where everything is that must not move.
fn places(window: &mut Window) -> Vec<Rectangle> {
    let labels = [
        "WHERE",
        "ORDER BY",
        "Limit",
        "Export…",
        "column 0",
        "old 0 0",
    ];
    let at = labels.map(|l| window.bounds(l).unwrap_or_else(|| panic!("no {l}")));
    at.into_iter().collect()
}

#[test]
fn a_field_that_was_not_run_says_so_there_and_at_the_rows() {
    for size in [SIZE, SMALLEST] {
        let (mut window, tab) = window(size);
        let before = places(&mut window);
        let empty = window.pixels(&Theme::Light, 1.0);
        let set = |field: usize, text: &str| match field {
            0 => write(tab, Clause::Where, text).to_vec(),
            1 => write(tab, Clause::OrderBy, text).to_vec(),
            _ => vec![Message::Limit(tab, text.into())],
        };
        for (field, new, same) in [(0, "id = 4", "  "), (1, "id", " "), (2, "50", "0200")] {
            update(&mut window, set(field, new));
            let words = if field == 2 { LIMIT } else { FIELD };
            assert_eq!(notes(&window), [words, PRESS], "{field}");
            assert_eq!(places(&mut window), before, "{field}");

            // It is drawn, below its own field, and not over anything else.
            let mark = window.bounds(words).unwrap();
            if let Some(seen) = window.visible(words) {
                let now = window.pixels(&Theme::Light, 1.0).part(seen);
                assert!(now != empty.part(seen), "{field}");
            } else {
                // In the smallest window the limit itself is not in view.
                assert!(field == 2 && size == SMALLEST);
            }
            let label = before[field];
            let next = before.get(field + 1).filter(|n| n.y == label.y);
            assert!(mark.y >= label.y + label.height && mark.x + 1.0 >= label.x - 6.0);
            assert!(next.is_none_or(|n| mark.x + mark.width <= n.x), "{field}");
            let export = window.bounds("Export…").unwrap();
            assert!(mark.y + mark.height <= export.y, "{mark:?} {export:?}");

            // Another text that asks for the same rows, and the old one.
            for old in [same, ""] {
                update(&mut window, set(field, old));
                assert_eq!(notes(&window), [""; 0], "{field}: {old:?}");
                update(&mut window, set(field, new));
            }
            let back = if field == 2 { "200" } else { "" };
            update(&mut window, set(field, back));
        }

        // More than one, and Enter takes it all away.
        update(&mut window, set(0, "id = 4"));
        update(&mut window, set(2, "50"));
        assert_eq!(notes(&window), [FIELD, LIMIT, PRESS]);
        update(&mut window, reload(tab));
        assert_eq!(notes(&window), [LOADING]);
        answer(&mut window, tab, Ok(rows("old")));
        assert_eq!(notes(&window), [""; 0]);
        assert_eq!(places(&mut window), before);
    }
}

#[test]
fn an_answer_without_rows_counts_and_an_error_does_not() {
    let (mut window, tab) = window(SIZE);
    let mut none = rows("");
    none.rows = Rows::default();
    update(&mut window, reload(tab));
    answer(&mut window, tab, Ok(none));
    update(&mut window, write(tab, Clause::Where, "id = 4"));
    assert_eq!(notes(&window), [FIELD, PRESS]);
    update(&mut window, reload(tab));
    answer(&mut window, tab, Err("no such column".into()));
    update(&mut window, write(tab, Clause::Where, "id = 5"));
    assert_eq!(notes(&window), [""; 0]);
}

/// The rows from before are kept then, but it is the error that is in view.
#[test]
fn a_server_that_is_gone_is_not_about_the_fields() {
    let (mut window, tab) = window(SIZE);
    let conn = window.app.tab(tab).unwrap().conn;
    update(&mut window, [Message::SortColumn(tab, 1)]);
    let failed = Response::Connected(conn, Err("gone".into()));
    update(&mut window, [Message::Worker(failed)]);
    update(&mut window, write(tab, Clause::Where, "id = 4"));
    let query = &data(&window, tab).query;
    assert!(!query.running && query.error.is_some() && !query.results.is_empty());
    assert_eq!(notes(&window), [""; 0]);
}

/// The app fills in the fields itself, and asks for the rows at once.
#[test]
fn a_click_that_changes_a_field_is_never_unapplied() {
    let (mut window, tab) = window(SIZE);
    // Three clicks: up, down and off.
    for _ in 0..3 {
        update(&mut window, [Message::SortColumn(tab, 1)]);
        assert_eq!(notes(&window), [LOADING]);
        // Another one before the answer.
        update(&mut window, [Message::SortColumn(tab, 1)]);
        assert_eq!(notes(&window), [LOADING]);
        answer(&mut window, tab, Ok(rows("old")));
        answer(&mut window, tab, Ok(rows("old")));
        assert!(!data(&window, tab).query.running);
        assert_eq!(notes(&window), [""; 0]);
    }

    // Back and forward through filters.
    update(&mut window, write(tab, Clause::Where, "id = 4"));
    update(&mut window, reload(tab));
    answer(&mut window, tab, Ok(rows("old")));
    for (forward, filter) in [(false, ""), (true, "id = 4")] {
        update(&mut window, [Message::Navigate { forward }]);
        assert_eq!(data(&window, tab).filter.text(), filter);
        assert!(data(&window, tab).query.running);
        assert_eq!(notes(&window), [LOADING]);
        answer(&mut window, tab, Ok(rows("old")));
        assert_eq!(notes(&window), [""; 0]);
    }

    let conn = window.app.tab(tab).unwrap().conn;
    update(&mut window, [open(conn, "customers")]);
    assert_eq!(notes(&window), [""; 0]);
    update(&mut window, [open(conn, "orders")]);
    assert_eq!(notes(&window), [""; 0]);
}

#[test]
fn old_rows_say_so_for_as_long_as_they_are_there() {
    let (mut window, tab) = window(SIZE);
    // The same rows again: nothing to say.
    update(&mut window, reload(tab));
    for _ in 0..2 {
        assert_eq!(notes(&window), [""; 0]);
        window.app.motion.now += Duration::from_millis(1000);
    }
    // Something else, asked for during that.
    update(&mut window, [Message::SortColumn(tab, 1)]);
    assert_eq!(notes(&window), [LOADING]);
    answer(&mut window, tab, Ok(rows("old")));
    assert_eq!(notes(&window), [LOADING], "those are not it yet");

    // It stays where it is when the line shows that it takes long.
    let at = window.visible(LOADING).unwrap();
    window.app.motion.now += Duration::from_millis(1000);
    assert!(window.texts().iter().any(|t| t.starts_with("loading…")));
    assert_eq!(window.visible(LOADING), Some(at));
    // What is typed now is for later.
    update(&mut window, write(tab, Clause::Where, "id = "));
    assert_eq!(notes(&window), [FIELD, LOADING]);
    answer(&mut window, tab, Ok(rows("new")));
    assert_eq!(notes(&window), [FIELD, PRESS]);
}

/// It comes slowly after a click, so it can't be seen when the rows are quick.
/// After typing it is there already, and only its words change.
#[test]
fn the_note_does_not_flicker() {
    for typed in [false, true] {
        let (mut window, tab) = window(SIZE);
        let place = |window: &mut Window| {
            let bar = window.visible("Export…").unwrap();
            let right = window.size.width - 40.0;
            let from = bar.x + bar.width + 20.0;
            Rectangle::new((from, bar.y).into(), Size::new(right - from, bar.height))
        };
        let place = place(&mut window);
        let look = |window: &mut Window| window.pixels(&Theme::Light, 1.0).part(place);
        let empty = look(&mut window);
        if typed {
            update(&mut window, write(tab, Clause::OrderBy, "id"));
            assert!(look(&mut window) != empty);
            update(&mut window, reload(tab));
        } else {
            update(&mut window, [Message::SortColumn(tab, 1)]);
        }
        window.app.motion.now = data(&window, tab).query.started.unwrap();
        assert_eq!(look(&mut window) == empty, !typed);
        window.app.motion.now += Duration::from_millis(200);
        assert!(look(&mut window) != empty);
        answer(&mut window, tab, Ok(rows("old")));
        assert!(look(&mut window) == empty);
    }
}

/// In the smallest window, also with little room next to the navigator.
#[test]
fn the_note_at_the_rows_is_in_view() {
    let width = |words| {
        let (mut window, tab) = window(SIZE);
        update(&mut window, write(tab, Clause::Where, "id = 4"));
        if words == LOADING {
            update(&mut window, reload(tab));
        }
        window.bounds(words).unwrap().width
    };
    let widths = [LOADING, PRESS].map(width);
    for (size, ratio) in [
        (SIZE, 0.2),
        (SMALLEST, 0.3),
        (SMALLEST, 0.5),
        (SMALLEST, 0.55),
        (SMALLEST, 0.6),
        (SMALLEST, 0.7),
    ] {
        for typed in [false, true] {
            let (mut window, tab) = window(size);
            let Node::Split { id: split, .. } = window.app.panes.layout() else {
                panic!("no panes");
            };
            let split = *split;
            update(
                &mut window,
                [Message::PaneResized(ResizeEvent { split, ratio })],
            );
            let words = if typed {
                update(&mut window, write(tab, Clause::Where, "id = 4"));
                PRESS
            } else {
                update(&mut window, [Message::SortColumn(tab, 1)]);
                window.app.motion.now += Duration::from_millis(1000);
                LOADING
            };
            let note = window.visible(words).expect("the note");
            let whole = widths[usize::from(typed)];
            assert!(note.width >= whole - 0.1, "{size:?} {ratio}: {note:?}");
            assert!(note.x + note.width <= size.0);
            for other in ["100 row(s)", "Export…"] {
                if let Some(other) = window.visible(other) {
                    assert!(other.x + other.width <= note.x, "{size:?} {ratio}");
                }
            }
        }
    }
}

/// Clicks and keys still get to the field that has the words below it.
#[test]
fn typing_goes_on_when_the_words_come() {
    let (mut window, tab) = window(SIZE);
    window.click("WHERE");
    window.send(iced_test::simulator::typewrite("id = 45").collect());
    assert_eq!(data(&window, tab).filter.text(), "id = 45");
    assert_eq!(notes(&window), [FIELD, PRESS]);
    window.key(Named::Enter);
    assert!(data(&window, tab).query.running);
    assert_eq!(notes(&window), [LOADING]);
}

const SETTINGS: &str = "Loaded before the settings of Shop changed";

#[tokio::test]
async fn rows_from_before_other_settings_say_that_first() {
    let (mut window, tab) = window(SIZE);
    let conn = window.app.tab(tab).unwrap().conn;
    update(&mut window, write(tab, Clause::Where, "id = 4"));
    update(
        &mut window,
        [
            Message::Do(Action::EditConnection(conn)),
            Message::Dialog(DialogMessage::Port("3307".into())),
            Message::Dialog(DialogMessage::Save),
        ],
    );
    let says = |w: &Window| w.texts().iter().any(|t| t.starts_with(SETTINGS));
    assert!(says(&window));
    assert_eq!(notes(&window), [""; 0]);
    let all = copy(&mut window, Message::CopyResult(tab)).await;
    assert!(all.contains(&format!("{SETTINGS}.")), "{all}");
    // Its button runs the fields too.
    update(&mut window, reload(tab));
    assert!(says(&window));
    assert_eq!(notes(&window), [""; 0]);
    answer(&mut window, tab, Ok(rows("new")));
    assert!(!says(&window));
    assert_eq!(notes(&window), [""; 0]);
}

const NOT_APPLIED: &str = "From before what you typed, which is not applied yet.";

/// What the notification says after a copy.
async fn copy(window: &mut Window, message: Message) -> String {
    window.app.toasts.clear();
    window.update(message).await;
    let toast = window.app.toasts.last();
    toast.expect("a notification").body.clone()
}

#[tokio::test]
async fn copies_and_exports_say_it_too() {
    let (mut window, tab) = window(SIZE);
    let plain = copy(&mut window, Message::CopyResult(tab)).await;
    assert!(plain.contains("100 row(s) as TSV") && !plain.contains("before"));

    update(&mut window, write(tab, Clause::Where, "id = 4"));
    let all = copy(&mut window, Message::CopyResult(tab)).await;
    assert!(all.contains(NOT_APPLIED), "{all}");
    update(&mut window, [Message::OpenExport(tab)]);
    assert!(window.shows(NOT_APPLIED));
    assert!(window.shows("All (100 rows)"));
    let exported = copy(&mut window, Message::Export(ExportMessage::Copy)).await;
    assert!(exported.contains(NOT_APPLIED), "{exported}");

    update(&mut window, reload(tab));
    let loading = copy(&mut window, Message::CopyResult(tab)).await;
    let why = "These rows are from before, the new ones are still loading.";
    assert!(loading.contains(why), "{loading}");

    answer(&mut window, tab, Ok(rows("new")));
    update(&mut window, [Message::OpenExport(tab)]);
    assert!(window.shows("All (100 rows)") && !window.shows(NOT_APPLIED));
}
