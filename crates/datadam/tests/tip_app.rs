//! When tooltips come and go, with the delay they really have.

mod window;

use std::time::{Duration, Instant};

use datadam::app::{Action, App, Menu, Message};
use datadam_core::domain::{Cell, ColumnMeta, ConnectionConfig, DriverKind, ResultSet};
use iced::keyboard::key::Named;
use iced::{Event, Point, Rectangle, mouse, window as win};
use window::{Window, app_with, query_done};

const SIZE: (f32, f32) = (1000.0, 700.0);
const DELAY: u64 = 500;
const RUN: &str = "Selection or statement under the cursor";
const SCRIPT: &str = "Run all statements";

fn app() -> App {
    let mut app = app_with(datadam_core::testing::ports());
    app.motion.enabled = false;
    app
}

fn long(row: usize, column: usize) -> String {
    format!("{row}/{column} ") + "long ".repeat(60).trim_end()
}

/// A window whose frames come when a test says so.
struct Desk {
    window: Window,
    start: Instant,
    passed: u64,
}

impl Desk {
    /// An SQL tab with these rows of long values, two in each.
    fn new(rows: usize) -> Self {
        Self::with(rows, long)
    }

    fn with(rows: usize, value: impl Fn(usize, usize) -> String) -> Self {
        let meta = |i: usize| ColumnMeta {
            name: format!("column_{i}"),
            type_name: "TEXT".into(),
            origin: None,
        };
        let row = |r| (0..2).map(|c| Cell::Text(value(r, c))).collect();
        Self::of(vec![ResultSet {
            columns: (0..2).map(meta).collect(),
            rows: (0..rows).map(row).collect::<Vec<_>>().into(),
            ..ResultSet::default()
        }])
    }

    /// An SQL tab with these results.
    fn of(results: Vec<ResultSet>) -> Self {
        let mut app = app();
        let delay = app.tips.delay;
        let mut config = ConnectionConfig::new(DriverKind::MySql);
        config.name = "Bob".into();
        let conn = config.id;
        app.config.upsert(config);
        let (database, sql) = (None, "SELECT 1".to_string());
        let _ = app.update(Message::Do(Action::OpenSql {
            conn,
            database,
            sql,
        }));
        let tab = app.active_tab.expect("a tab");
        let _ = app.update(query_done(tab, "SELECT 1", Ok(results)));
        app.toasts.clear();
        let mut window = Window::new(app, SIZE);
        window.app.tips.delay = delay;
        let mut desk = Self {
            window,
            start: Instant::now(),
            passed: 0,
        };
        desk.after(0);
        desk
    }

    /// The frame that comes this many milliseconds after the last one.
    fn after(&mut self, ms: u64) {
        self.passed += ms;
        let now = self.start + Duration::from_millis(self.passed);
        self.window
            .send(vec![Event::Window(win::Event::RedrawRequested(now))]);
    }

    fn hover(&mut self, label: &str) {
        self.window.hover(label);
        self.after(0);
    }

    fn move_to(&mut self, at: Point) {
        self.window.move_to(at);
        self.after(0);
    }

    fn shows(&mut self, text: &str) -> bool {
        !self.window.visible_all(text).is_empty()
    }

    fn opened(&mut self, label: &str, tip: &str) {
        self.hover(label);
        self.after(DELAY);
        assert!(self.shows(tip), "{label}");
    }

    /// The value of a cell as it is in the grid, cut.
    fn cell(&mut self, row: usize, column: usize) -> Point {
        let x = if column == 0 { "column_0" } else { "column_1" };
        let header = self.window.bounds(x).expect("a header");
        Point::new(
            header.x + 10.0,
            header.center_y() + 24.0 * (row as f32 + 1.0),
        )
    }

    /// Whether all of this value is there. A cell never has all of it.
    fn shows_value(&mut self, row: usize, column: usize) -> bool {
        self.shows(&long(row, column))
    }

    /// How much is on top, in pixels. The mouse leaves the window for this.
    fn covered(&mut self) -> usize {
        let all = Rectangle::with_size(self.window.size);
        let now = self.start + Duration::from_millis(self.passed);
        let theme = iced::Theme::Light;
        let with = self.window.pixels_at(&theme, 1.0, now).part(all);
        let cursor = std::mem::replace(&mut self.window.cursor, mouse::Cursor::Unavailable);
        let without = self.window.pixels_at(&theme, 1.0, now).part(all);
        self.window.cursor = cursor;
        with.iter().zip(&without).filter(|(a, b)| a != b).count()
    }
}

#[test]
fn the_app_waits_half_a_second() {
    assert_eq!(app().tips.delay, Duration::from_millis(DELAY));
}

#[test]
fn it_comes_after_the_delay() {
    let mut desk = Desk::new(0);
    desk.hover("▶ Run");
    desk.after(DELAY - 1);
    assert!(!desk.shows(RUN));
    desk.after(1);
    assert!(desk.shows(RUN));
    assert!(desk.shows("Ctrl+Enter"));
    desk.after(60_000);
    assert!(desk.shows(RUN), "it stays while the mouse does");
}

#[test]
fn the_time_without_the_mouse_does_not_count() {
    let mut desk = Desk::new(0);
    desk.after(60_000);
    desk.hover("▶ Run");
    assert!(!desk.shows(RUN));
}

#[test]
fn the_next_one_comes_at_once() {
    for (pause, at_once) in [(0, true), (299, true), (300, false)] {
        let mut desk = Desk::new(0);
        desk.opened("▶ Run", RUN);
        desk.move_to(Point::new(500.0, 690.0));
        assert!(!desk.shows(RUN));
        desk.after(pause);
        desk.hover("⏩ Script");
        assert_eq!(desk.shows(SCRIPT), at_once, "after {pause} ms");
    }
    // Also without a frame in between, in both directions.
    let mut desk = Desk::new(0);
    desk.opened("⏩ Script", SCRIPT);
    desk.hover("▶ Run");
    assert!(desk.shows(RUN) && !desk.shows(SCRIPT));
    desk.hover("⏩ Script");
    assert!(desk.shows(SCRIPT) && !desk.shows(RUN));
}

#[test]
fn one_that_did_not_come_yet_does_not_hurry_the_next() {
    let mut desk = Desk::new(0);
    desk.hover("▶ Run");
    desk.after(DELAY - 1);
    desk.hover("⏩ Script");
    assert!(!desk.shows(SCRIPT));
}

#[test]
fn a_value_comes_when_the_mouse_rests_on_it() {
    let mut desk = Desk::new(5);
    let at = desk.cell(1, 0);
    desk.move_to(at);
    desk.after(DELAY - 1);
    // Still on the same cell.
    desk.move_to(at + iced::Vector::new(5.0, 0.0));
    desk.after(DELAY - 1);
    assert!(!desk.shows_value(1, 0));
    desk.after(1);
    assert!(desk.shows_value(1, 0));

    // The cell next to it waits too.
    let next = desk.cell(1, 1);
    desk.move_to(next);
    assert!(!desk.shows_value(1, 0) && !desk.shows_value(1, 1));
    desk.after(DELAY);
    assert!(desk.shows_value(1, 1));
}

#[test]
fn it_closes_until_the_mouse_has_left() {
    type Close = fn(&mut Window);
    let ways: [(&str, Close); 4] = [
        ("click", |w| {
            let press = mouse::Event::ButtonPressed(mouse::Button::Middle);
            let release = mouse::Event::ButtonReleased(mouse::Button::Middle);
            w.send(vec![Event::Mouse(press), Event::Mouse(release)]);
        }),
        ("wheel", |w| {
            let delta = mouse::ScrollDelta::Lines { x: 0.0, y: -1.0 };
            w.send(vec![Event::Mouse(mouse::Event::WheelScrolled { delta })]);
        }),
        ("key", |w| w.key(Named::Shift)),
        ("other window", |w| {
            w.send(vec![Event::Window(win::Event::Unfocused)]);
        }),
    ];
    for (way, close) in ways {
        let mut desk = Desk::new(0);
        desk.opened("▶ Run", RUN);
        close(&mut desk.window);
        assert!(!desk.shows(RUN), "{way}");
        desk.after(2_000);
        assert!(!desk.shows(RUN), "{way}, later");
        desk.move_to(Point::new(500.0, 690.0));
        desk.after(1_000);
        desk.opened("▶ Run", RUN);
    }
}

#[test]
fn none_comes_over_what_is_typed() {
    let mut desk = Desk::new(0);
    desk.hover("▶ Run");
    desk.window.key(Named::ArrowDown);
    desk.after(DELAY);
    assert!(!desk.shows(RUN));
}

#[test]
fn none_comes_over_a_menu() {
    let mut desk = Desk::new(0);
    desk.opened("▶ Run", RUN);
    let menu = Message::ShowMenuAt(Menu::Help, Point::new(600.0, 300.0));
    let _ = desk.window.app.update(menu);
    desk.after(0);
    assert!(!desk.shows(RUN));
    desk.after(DELAY);
    assert!(!desk.shows(RUN));
}

#[test]
fn after_a_scroll_the_new_value_under_the_mouse_has_its_own() {
    let mut desk = Desk::new(200);
    let at = desk.cell(3, 0);
    desk.move_to(at);
    desk.after(DELAY);
    assert!(desk.shows_value(3, 0));
    // Far enough for other rows to take the place of these.
    for _ in 0..30 {
        let delta = mouse::ScrollDelta::Lines { x: 0.0, y: -1.0 };
        let wheel = mouse::Event::WheelScrolled { delta };
        desk.window.send(vec![Event::Mouse(wheel)]);
        desk.after(16);
    }
    let shown = |desk: &mut Desk| (0..200).find(|row| desk.shows_value(*row, 0));
    assert_eq!(shown(&mut desk), None);
    desk.after(DELAY);
    let row = shown(&mut desk).expect("the value that is there now");
    assert!(row > 20, "{row}");
}

#[test]
fn a_value_with_many_lines_leaves_its_row_in_view() {
    for value in ["line\n".repeat(300), "x".repeat(2000)] {
        let mut desk = Desk::with(5, |_, _| value.clone());
        let at = desk.cell(1, 0);
        desk.move_to(at);
        let theme = iced::Theme::Light;
        let row = Rectangle::new(Point::new(at.x, at.y - 11.0), iced::Size::new(150.0, 22.0));
        let now = |desk: &Desk| desk.start + Duration::from_millis(desk.passed);
        let time = now(&desk);
        let before = desk.window.pixels_at(&theme, 1.0, time).part(row);
        desk.after(DELAY);
        assert!(desk.covered() > 1000);
        let time = now(&desk);
        let after = desk.window.pixels_at(&theme, 1.0, time).part(row);
        let changed = before.iter().zip(&after).filter(|(a, b)| a != b).count();
        // The shadow comes near its edge.
        assert!(changed < 700, "{changed} of {}", before.len());
    }
}

#[test]
fn only_the_part_in_view_of_a_cell_counts() {
    let mut desk = Desk::new(5);
    desk.window.size.width = 700.0;
    desk.after(0);
    let at = desk.cell(1, 0);
    desk.move_to(at);
    let delta = mouse::ScrollDelta::Pixels { x: -200.0, y: 0.0 };
    let wheel = mouse::Event::WheelScrolled { delta };
    desk.window.send(vec![Event::Mouse(wheel)]);
    desk.move_to(Point::new(500.0, 690.0));
    desk.move_to(at + iced::Vector::new(50.0, 0.0));
    desk.after(DELAY);
    let tip = desk.window.visible(&long(1, 0)).expect("the value");
    assert!(tip.x > at.x - 70.0 && tip.x < at.x, "{tip:?} at {at:?}");
}

#[test]
fn none_comes_while_a_button_is_down() {
    let mut desk = Desk::new(5);
    let (from, to) = (desk.cell(0, 0), desk.cell(2, 0));
    let button = mouse::Button::Left;
    desk.move_to(from);
    let press = Event::Mouse(mouse::Event::ButtonPressed(button));
    desk.window.send(vec![press]);
    desk.move_to(to);
    desk.after(DELAY);
    assert!(!desk.shows_value(2, 0), "selecting");
    let release = Event::Mouse(mouse::Event::ButtonReleased(button));
    desk.window.send(vec![release]);
    desk.after(0);
    desk.after(DELAY);
    assert!(desk.shows_value(2, 0), "selected");
}

/// More results than fit, with more rows on the server.
fn many_results() -> Desk {
    let meta = ColumnMeta {
        name: "id".into(),
        type_name: "INT".into(),
        origin: None,
    };
    let one = ResultSet {
        columns: vec![meta],
        rows: vec![vec![Cell::Text("1".into())]; 1000].into(),
        truncated: true,
        ..ResultSet::default()
    };
    Desk::of(vec![one; 40])
}

#[test]
fn the_arrows_to_the_other_results_have_theirs() {
    let mut desk = many_results();
    let says = [
        ("«", "First result"),
        ("‹", "Earlier results"),
        ("›", "Later results"),
        ("»", "Last result"),
    ];
    for (arrow, tip) in says {
        desk.move_to(Point::new(500.0, 690.0));
        desk.after(1000);
        desk.hover(arrow);
        desk.after(DELAY - 1);
        assert!(!desk.shows(tip), "{arrow} too soon");
        desk.after(1);
        assert!(desk.shows(tip), "{arrow}");
    }
}

#[test]
fn the_rows_of_a_result_are_there_in_full_when_they_are_cut() {
    let mut desk = many_results();
    desk.window.size.width = 560.0;
    desk.after(0);
    let cut = desk.window.visible_start("First 1").expect("the rows");
    let all = "First 1,000 row(s) · run this statement alone for more";
    let full = |desk: &mut Desk| desk.window.visible_all(all).len();
    assert_eq!(full(&mut desk), 0, "it is cut");
    desk.move_to(cut.center());
    desk.after(DELAY);
    assert_eq!(full(&mut desk), 1);
}
