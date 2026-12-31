//! Where values are in the result grid: numbers at the right, and the row
//! numbers centred and always in view.

mod window;

use datadam::app::{Action, Message, grid_body_id, grid_header_id};
use datadam::ui::style;
use datadam::ui::text_width::measure;
use datadam::worker::Response;
use datadam_core::domain::{Cell, ColumnMeta, ConnectionConfig, Dialect, DriverKind, ResultSet};
use datadam_core::testing::script;
use iced::widget::operation::{self, AbsoluteOffset};
use iced::{Point, Rectangle, Size, Theme};
use iced_test::selector::Candidate;
use window::{Window, app_with, wait_for};

/// Wide enough for the row numbers.
const NUMBER_WIDTH: f32 = 52.0;
const ROW_HEIGHT: f32 = 24.0;
const PADDING: f32 = 6.0;

fn window(columns: &[(&str, &str)], rows: Vec<Vec<Cell>>) -> (Window, u64) {
    let mut app = app_with(datadam_core::testing::ports());
    app.motion.enabled = false;
    let mut c = ConnectionConfig::new(DriverKind::MySql);
    c.password = "secret".into();
    let conn = c.id;
    app.config.upsert(c);
    let _ = app.update(Message::Do(Action::OpenSql {
        conn,
        database: None,
        sql: "SELECT 1".into(),
    }));
    let tab = app.active_tab.unwrap();
    let columns = columns.iter().map(|(name, type_name)| ColumnMeta {
        name: (*name).into(),
        type_name: (*type_name).into(),
        origin: None,
    });
    let result = ResultSet {
        columns: columns.collect(),
        rows: rows.into(),
        ..ResultSet::default()
    };
    let _ = app.update(Message::Worker(Response::QueryDone {
        tab,
        sql: script(Dialect::MySql, "SELECT 1"),
        result: Ok(vec![result].into()),
        lost_session: false,
        in_transaction: Some(false),
        session_database: None,
    }));
    (Window::new(app, (1200.0, 700.0)), tab)
}

fn text(s: &str) -> Cell {
    Cell::Text(s.into())
}

/// More columns than fit in the window.
fn wide() -> (Window, u64) {
    let names: Vec<String> = (0..40).map(|i| format!("column_{i}")).collect();
    let columns: Vec<_> = names.iter().map(|n| (n.as_str(), "VAR_STRING")).collect();
    window(&columns, vec![vec![text("WWWWWWWW"); 40]; 5])
}

fn right(r: Rectangle) -> f32 {
    r.x + r.width
}

/// The header and the cells of the row numbers.
fn numbers(window: &mut Window) -> Rectangle {
    let sign = window.visible("#").expect("the header of the row numbers");
    Rectangle::new(
        Point::new(sign.center_x() - NUMBER_WIDTH / 2.0, sign.y - 3.0),
        Size::new(NUMBER_WIDTH, 6.0 * ROW_HEIGHT),
    )
}

fn scroll_right(window: &mut Window, tab: u64, x: f32) {
    for id in [grid_body_id(tab), grid_header_id(tab)] {
        let offset = AbsoluteOffset {
            x: Some(x),
            y: None,
        };
        wait_for(window.finish(operation::scroll_to(id, offset)));
    }
    // The app hears of it with the next frame, and builds other columns.
    window.redraw();
}

#[test]
fn numbers_are_at_the_right_and_text_at_the_left() {
    let columns = [
        ("amount", "LONGLONG"),
        ("a_label", "VAR_STRING"),
        ("z", "TINY"),
    ];
    let rows = vec![
        vec![text("7"), text("42"), text("1")],
        vec![text("15000"), text("4200"), text("2")],
        vec![Cell::Null, text("x"), text("3")],
    ];
    let (mut window, _) = window(&columns, rows);
    let mut at = |s: &str| window.visible(s).unwrap_or_else(|| panic!("{s}"));

    let label = at("a_label").x;
    assert_eq!(at("42").x, label);
    assert_eq!(at("4200").x, label);

    // Up to what a cell keeps free at its right and the next at its left.
    let edge = label - 2.0 * PADDING;
    for value in ["7", "15000", "NULL"] {
        assert!((right(at(value)) - edge).abs() < 0.5, "{value}");
    }
    let header = right(at("amount"));
    // The button reaches the edge of the cell.
    let button = edge + PADDING - ROW_HEIGHT;
    assert!(
        header < button && header > button - 6.0,
        "beside the sort button"
    );
}

/// The first digits matter most.
#[test]
fn a_number_that_does_not_fit_keeps_its_first_digits() {
    let long = "9".repeat(65);
    let columns = [("a", "NEWDECIMAL"), ("b", "VAR_STRING")];
    let (mut window, _) = window(&columns, vec![vec![text(&long), text("x")]]);
    let left = numbers(&mut window);
    let shown = window.visible_start(&long[..40]).unwrap();
    assert!((shown.x - right(left) - PADDING).abs() < 0.5, "{shown:?}");
}

#[test]
fn row_numbers_are_centred() {
    let (mut window, _) = window(&[("a", "VAR_STRING")], vec![vec![text("x")]; 10]);
    window.size.height = 900.0;
    let centre = window.visible("#").unwrap().center_x();
    for number in ["2", "10"] {
        let shown = window.visible(number).unwrap().center_x();
        assert!((shown - centre).abs() < 0.5, "{number}");
    }
}

#[test]
fn row_numbers_stay_in_view() {
    for theme in [Theme::Light, Theme::Dark] {
        let (mut window, tab) = wide();
        let column = numbers(&mut window);
        // Without the line that separates them from what is behind, and without
        // the upper edge: that is a part of a pixel, which the software renderer
        // mixes with what is behind.
        let inside = Rectangle {
            y: column.y + 1.0,
            width: column.width - 2.0,
            height: column.height - 1.0,
            ..column
        };
        let before = window.pixels(&theme, 1.0);
        scroll_right(&mut window, tab, 130.0);
        let after = window.pixels(&theme, 1.0);
        assert!(before.part(inside) == after.part(inside), "{theme}");

        let beside = Rectangle {
            x: right(column) + 1.0,
            ..column
        };
        assert!(before.part(beside) != after.part(beside), "the rest moves");
    }
}

#[test]
fn a_click_on_a_row_number_in_a_scrolled_grid_selects_the_row() {
    let (mut window, tab) = wide();
    let column = numbers(&mut window);
    scroll_right(&mut window, tab, 130.0);
    let second = Point::new(column.center_x(), column.y + 2.5 * ROW_HEIGHT);

    window.sent.clear();
    window.click_at(second);
    let pressed = |w: &Window, row| {
        w.sent
            .iter()
            .any(|m| matches!(m, Message::RowPress { row: r, .. } if *r == row))
    };
    assert!(pressed(&window, 1), "{:?}", window.sent);
    let cell = |m: &Message| matches!(m, Message::CellPress { .. } | Message::CellEnter { .. });
    assert!(!window.sent.iter().any(cell), "not the cell behind it");

    window.sent.clear();
    window.click_at(Point::new(right(column) + 5.0, second.y));
    assert!(window.sent.iter().any(cell), "the cell beside it");

    // The same for the header: no sorting by the column behind it.
    window.sent.clear();
    window.click_at(Point::new(column.center_x(), column.y + ROW_HEIGHT / 2.0));
    let sorts = |m: &Message| matches!(m, Message::SortColumn(..));
    assert!(!window.sent.iter().any(sorts), "{:?}", window.sent);
}

/// The rows of the grid in the window, and how large everything in them is.
fn grid(window: &mut Window, tab: u64) -> (Rectangle, Size) {
    let mut found = None;
    let wanted = grid_body_id(tab);
    window.select(|candidate: Candidate<'_>| {
        if let Candidate::Scrollable {
            id,
            bounds,
            content_bounds,
            ..
        } = candidate
            && id == Some(&wanted)
        {
            found = Some((bounds, content_bounds.size()));
        }
        None
    });
    found.expect("a grid")
}

/// The width of a scrollbar of iced.
const SCROLLBAR: f32 = 10.0;

#[test]
fn the_last_column_can_be_scrolled_clear_of_the_scrollbar() {
    let names: Vec<String> = (0..20).map(|i| format!("column_{i}")).collect();
    let mut columns: Vec<_> = names.iter().map(|n| (n.as_str(), "VAR_STRING")).collect();
    columns.push(("note", "VAR_STRING"));
    columns.push(("amount", "LONGLONG"));
    let row = |i: usize| {
        let mut cells = vec![text("WWWWWWWW"); 20];
        cells.extend([text(&format!("n{i}")), text(&(126_000 + i).to_string())]);
        cells
    };
    let (mut window, tab) = window(&columns, (0..300).map(row).collect());
    let (bounds, content) = grid(&mut window, tab);
    assert!(content.width > bounds.width && content.height > bounds.height);
    scroll_right(&mut window, tab, 1.0e6);

    let value = window.visible("126003").expect("the last column");
    assert!(value.width > 40.0, "all of its digits: {value:?}");
    let clear = right(bounds) - SCROLLBAR;
    assert!(right(value) <= clear, "{value:?} ends before {clear}");
    // Not farther than needed, and the header goes along.
    assert!(right(value) > clear - 20.0, "{value:?}");
    let (name, cell) = (window.visible("note"), window.visible("n3"));
    assert_eq!(name.map(|r| r.x), cell.map(|r| r.x));
}

#[test]
fn columns_that_fit_do_not_scroll() {
    let columns = [("a", "VAR_STRING"), ("b", "VAR_STRING"), ("c", "LONGLONG")];
    let rows = vec![vec![text(&"x".repeat(30)), text(&"y".repeat(30)), text("4711")]; 100];
    let (mut window, tab) = window(&columns, rows);
    let (bounds, _) = grid(&mut window, tab);
    let value = window.visible("4711").expect("the last column");
    let columns = right(value) + PADDING - bounds.x;
    // Windows in which they fit easily, just, and not anymore.
    let mut seen = [false; 2];
    for width in 900..1100 {
        window.size.width = width as f32;
        let (bounds, content) = grid(&mut window, tab);
        let room = bounds.width - columns;
        // Next to the vertical scrollbar.
        let scrolls = content.width > bounds.width + 0.01;
        assert_eq!(scrolls, room < 14.0 - 0.01, "with {room} beside them");
        seen[usize::from(scrolls)] = true;
    }
    assert_eq!(seen, [true; 2]);
}

/// What the cells of a column of 360 wide show of these values, which all start
/// with the same characters.
fn shown(values: &[String], mono: bool) -> Vec<String> {
    let rows = values.iter().map(|v| vec![text(v)]).collect();
    let (mut window, _) = window(&[("a", "VAR_STRING")], rows);
    window.app.mono_grid = mono;
    let start: String = values[0].chars().take(20).collect();
    let mut texts = window.texts();
    texts.retain(|t| t.starts_with(&start));
    assert_eq!(texts.len(), values.len(), "all rows are there");
    texts
}

/// Only the "…" tells that there are more lines, or the part of it that fits.
#[test]
fn a_first_line_that_just_fits_shows_that_more_lines_follow() {
    // A window loads the fonts, so there is one before anything is measured.
    drop(shown(&["x".into()], false));
    // Up to the border of the cell.
    let edge = 360.0 - PADDING;
    let wide = |s: &str| measure(s, style::size::BODY, style::SANS, f32::INFINITY).width;
    let dots = wide("…");
    let arrows = "--> <-- ==> <-> ";
    for words in [
        "AVATo ",
        "customer order number ",
        "é",
        arrows,
        "<==>",
        "=> ",
    ] {
        // Only ASCII is laid out in another way, with a "…" as well.
        for start in ["", "é "] {
            let ascii = start.is_empty() && words.is_ascii();
            // Where the line ends in its cell.
            let end = |line: &str| match ascii {
                true => wide(line),
                false => wide(&format!("{line}…")) - dots,
            };
            let mut first = String::from(start);
            for c in words.chars().cycle() {
                if end(&first) > edge - 35.0 {
                    break;
                }
                first.push(c);
            }
            // About three pixels more each time.
            let firsts: Vec<_> = (1..=22)
                .map(|i| format!("{first}{}", "i".repeat(i)))
                .collect();
            let values: Vec<_> = firsts.iter().map(|f| format!("{f}\nsecond line")).collect();
            let [mut all, mut part, mut none] = [0; 3];
            let one = shown(&firsts, false);
            for ((first, shown), one) in firsts.iter().zip(shown(&values, false)).zip(one) {
                let end = end(first);
                if end <= edge {
                    assert_eq!(shown, format!("{first}…"));
                } else if ascii && end > edge + 2.0 {
                    assert_eq!(shown, one);
                }
                *match end {
                    _ if end + dots <= edge => &mut all,
                    _ if end <= edge => &mut part,
                    _ => &mut none,
                } += 1;
            }
            assert!(all > 2 && part > 1 && none > 2, "{all} {part} {none}");
        }
    }
}

/// The end of the line cannot be seen, so it does not look complete. To lay out a
/// "…" past the edge takes twice as long, for the letters before it too.
#[test]
fn a_first_line_wider_than_its_cell_is_laid_out_as_a_value_of_one_line() {
    for mono in [false, true] {
        for part in ["a -> To ", "é", "日本", "e\u{301}x"] {
            // One that is not ASCII can be narrower than its characters.
            let short = if part.is_ascii() { 70 } else { 110 };
            let firsts = [short, 120, 199, 200, 201, 220]
                .map(|length| part.chars().cycle().take(length).collect::<String>());
            let one = shown(&firsts, mono);
            for end in ["\nsecond line", "\r\n", "\n\n"] {
                let several = firsts.each_ref().map(|first| format!("{first}{end}"));
                assert_eq!(shown(&several, mono), one, "{mono}");
            }
        }
    }
}

/// From right to left the end of a line is at the left of its cell, so it is seen
/// however long the line is.
#[test]
fn a_long_line_from_right_to_left_shows_that_more_lines_follow() {
    for word in ["שלום ", "مرحبا "] {
        let first = word.repeat(30);
        let shown = shown(&[format!("{first}\nsecond line")], false);
        assert_eq!(shown, [format!("{first}…")]);
    }
}
