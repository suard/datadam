//! Selecting text in the log with the mouse, and copying it.

use std::collections::HashMap;
use std::time::Duration;

use datadam::app::{Action, Menu, Message};
use datadam_core::domain::{Cell, DriverKind, ResultSet};
use datadam_core::testing::column_meta;
use iced::{Event, Point, Rectangle, Theme, mouse, window};

use crate::window::{Window, app_with, connected, query_done, run, wait_for};

/// A log with only these lines.
fn log(lines: impl IntoIterator<Item = String>) -> Window {
    let mut app = app_with(datadam_core::testing::ports());
    app.motion.enabled = false;
    // At its first message the app can log a line of its own, on a Mac.
    let _ = app.update(Message::CloseMenu);
    app.log = lines.into_iter().collect();
    app.log_view.logged = app.log.len() as u64;
    Window::new(app, (1000.0, 700.0))
}

fn two_lines() -> Window {
    log(["Exported to /home/tim/t.csv", "Connected to acc"].map(String::from))
}

/// The point before character `at` of a line that is in view.
fn before(window: &mut Window, line: &str, at: usize) -> Point {
    let bounds = window.visible(line).expect("the line is in view");
    let wide = bounds.width / line.chars().count() as f32;
    Point::new(bounds.x + wide * at as f32, bounds.center_y())
}

fn button(window: &mut Window, press: bool) {
    press_or_release(window, mouse::Button::Left, press);
}

fn press_or_release(window: &mut Window, button: mouse::Button, press: bool) {
    window.send(vec![Event::Mouse(if press {
        mouse::Event::ButtonPressed(button)
    } else {
        mouse::Event::ButtonReleased(button)
    })]);
}

fn drag(window: &mut Window, from: Point, to: Point) {
    window.move_to(from);
    button(window, true);
    window.move_to(to);
    button(window, false);
}

/// What Ctrl+C puts on the clipboard.
fn copied(window: &mut Window) -> Option<String> {
    let task = window.app.update(Message::CopySelection);
    wait_for(run(task)).copied.pop()
}

#[test]
fn a_part_of_the_log_is_selected_and_copied() {
    let mut window = two_lines();
    assert_eq!(copied(&mut window), None);
    let from = before(&mut window, "Exported to /home/tim/t.csv", 12);
    let to = before(&mut window, "Connected to acc", 9);
    for (from, to) in [(from, to), (to, from)] {
        drag(&mut window, from, to);
        let text = copied(&mut window);
        assert_eq!(text.as_deref(), Some("/home/tim/t.csv\nConnected"));
        // Released: it does not follow the mouse any more.
        window.move_to(Point::new(from.x + 30.0, from.y));
        assert_eq!(copied(&mut window), text);
    }
}

#[test]
fn two_clicks_select_a_path_and_three_the_line() {
    let mut window = two_lines();
    let line = "Exported to /home/tim/t.csv";
    let at = before(&mut window, line, 17);
    window.move_to(at);
    for expect in [None, Some("/home/tim/t.csv"), Some(line)] {
        button(&mut window, true);
        button(&mut window, false);
        assert_eq!(copied(&mut window).as_deref(), expect);
    }
}

#[test]
fn select_all_takes_the_log_when_that_was_clicked_last() {
    let mut window = two_lines();
    window.tell(Message::SelectAll);
    assert_eq!(copied(&mut window), None);
    let at = before(&mut window, "Connected to acc", 3);
    window.click_at(at);
    window.tell(Message::SelectAll);
    let all = "Exported to /home/tim/t.csv\nConnected to acc";
    assert_eq!(copied(&mut window).as_deref(), Some(all));
    // A click somewhere else, or Escape.
    window.tell(Message::Escape);
    assert_eq!(copied(&mut window), None);
    window.click_at(at);
    window.tell(Message::SelectAll);
    window.click_at(Point::new(600.0, 200.0));
    assert!(window.app.log_view.selection.is_none());
}

#[test]
fn a_wrapped_line_is_copied_without_its_breaks() {
    let long = format!("start {}end", "some words ".repeat(20));
    let mut window = log([long.clone()]);
    let title = window.visible("Log").unwrap();
    let first = Point::new(title.x, title.y + title.height + 14.0);
    drag(&mut window, first, Point::new(990.0, 690.0));
    assert_eq!(copied(&mut window), Some(long));
}

/// Lines that come meanwhile move the others up, and the oldest ones go.
#[test]
fn a_selection_stays_with_its_text() {
    let mut window = log((0..500).map(|i| format!("line number {i}.")));
    let from = before(&mut window, "line number 499.", 0);
    let to = before(&mut window, "line number 499.", 16);
    drag(&mut window, from, to);
    for i in 0..3 {
        window.app.log.remove(0);
        window.app.log.push(format!("new {i}"));
        window.app.log_view.logged += 1;
    }
    assert_eq!(copied(&mut window).as_deref(), Some("line number 499."));
}

#[test]
fn dragging_above_the_log_scrolls_it() {
    let mut window = log((0..300).map(|i| format!("line number {i}.")));
    let from = before(&mut window, "line number 299.", 16);
    window.move_to(from);
    button(&mut window, true);
    window.move_to(Point::new(from.x, 300.0));
    let mut frames = 0;
    while window.next_frame != window::RedrawRequest::Wait {
        window.tasks.clear();
        window.redraw_at(window.now + Duration::from_millis(50));
        for task in std::mem::take(&mut window.tasks) {
            wait_for(window.finish(task));
        }
        frames += 1;
        assert!(frames < 2_000, "it stops at the top");
    }
    assert!(frames > 5, "not at once: {frames}");
    button(&mut window, false);
    assert!(window.visible("line number 0.").is_some());
    let text = copied(&mut window).unwrap();
    assert!(text.ends_with("\nline number 299."));
    assert!(text.lines().count() == 300, "{}", text.lines().count());
}

#[test]
fn the_scrollbar_does_not_select() {
    let mut window = log((0..300).map(|i| format!("line number {i}.")));
    let y = before(&mut window, "line number 299.", 0).y;
    drag(
        &mut window,
        Point::new(990.0, y),
        Point::new(990.0, y - 40.0),
    );
    assert!(window.app.log_view.selection.is_none());
    assert!(window.app.log_view.from_end > 0.0, "it scrolled");
}

/// What is behind the text changes there, and nowhere else.
#[test]
fn the_selection_is_drawn_behind_its_text() {
    let line = "Exported to /home/tim/t.csv";
    for theme in [Theme::Light, Theme::Dark] {
        // A new one: a press in the same place soon after is a double click.
        let mut window = two_lines();
        let (from, to) = (before(&mut window, line, 3), before(&mut window, line, 8));
        let plain = window.pixels(&theme, 1.0);
        drag(&mut window, from, to);
        let marked = window.pixels(&theme, 1.0);
        let bounds = window.visible(line).unwrap();
        let part = |x: f32, width: f32| Rectangle { x, width, ..bounds };
        let inside = part(from.x + 1.0, to.x - from.x - 2.0);
        let changed = plain.part(inside);
        let changed = changed.iter().zip(marked.part(inside));
        assert!(changed.filter(|(a, b)| **a != *b).count() > 100);
        // Where the letters were, they still are: most of it is the background.
        let marked_part = marked.part(inside);
        let mut count = HashMap::new();
        for pixel in &marked_part {
            *count.entry(*pixel).or_insert(0) += 1;
        }
        let (behind, _) = count.into_iter().max_by_key(|(_, n)| *n).unwrap();
        let letters = marked_part.iter().filter(|p| **p != behind).count();
        assert!((20..marked_part.len() / 2).contains(&letters), "{letters}");
        for same in [
            part(bounds.x, from.x - bounds.x - 1.0),
            part(to.x + 1.0, bounds.x + bounds.width - to.x - 1.0),
        ] {
            assert!(plain.part(same) == marked.part(same));
        }
    }
}

/// Two rows in an SQL tab, of which the first column is selected with the mouse. Then
/// the last line of the log is.
fn rows_and_log() -> (Window, u64) {
    let mut app = app_with(datadam_core::testing::ports());
    app.motion.enabled = false;
    let conn = connected(&mut app, DriverKind::MySql);
    let _ = app.update(Message::Do(Action::OpenSql {
        conn,
        database: None,
        sql: String::new(),
    }));
    let tab = app.active_tab.unwrap();
    let row = |a: &str, b: &str| vec![Cell::Text(a.into()), Cell::Text(b.into())];
    let result = ResultSet {
        columns: vec![column_meta("id", "text"), column_meta("name", "text")],
        rows: vec![row("one", "Ann"), row("two", "Bob")].into(),
        ..ResultSet::default()
    };
    let _ = app.update(query_done(tab, "", Ok(vec![result])));
    app.log = vec!["Connected to acc".into()];
    app.log_view.logged = 1;
    app.toasts.clear();
    let mut window = Window::new(app, (1000.0, 700.0));
    let (one, two) = (
        window.visible("one").unwrap(),
        window.visible("two").unwrap(),
    );
    drag(&mut window, one.center(), two.center());
    window.tell(Message::MouseReleased);
    select_log(&mut window);
    (window, tab)
}

fn select_log(window: &mut Window) {
    let from = before(window, "Connected to acc", 9);
    let to = before(window, "Connected to acc", 0);
    // The second time at once would be a double click.
    window.click_at(Point::new(from.x + 60.0, from.y));
    drag(window, from, to);
    assert_eq!(copied(window).as_deref(), Some("Connected"));
    window.app.toasts.clear();
}

fn right_click(window: &mut Window, label: &str) {
    window.hover(label);
    for press in [true, false] {
        press_or_release(window, mouse::Button::Right, press);
    }
}

/// What a click on an entry of the open menu puts on the clipboard.
fn chosen(window: &mut Window, entry: &str) -> Option<String> {
    window.tasks.clear();
    window.click(entry);
    let mut copied = Vec::new();
    for task in std::mem::take(&mut window.tasks) {
        let done = wait_for(run(task));
        copied.extend(done.copied);
        for message in done.messages {
            copied.extend(wait_for(run(window.app.update(message))).copied);
        }
    }
    copied.pop()
}

/// What Ctrl+C copies, when that is made in the background.
fn copied_rows(window: &mut Window) -> Option<String> {
    let done = wait_for(run(window.app.update(Message::CopySelection)));
    let mut copied = done.copied;
    for message in done.messages {
        copied.extend(wait_for(run(window.app.update(message))).copied);
    }
    copied.pop()
}

#[test]
fn the_menu_of_the_rows_copies_the_rows_and_not_the_log() {
    let (mut window, tab) = rows_and_log();
    right_click(&mut window, "two");
    let entry = "Copy selection (TSV)";
    assert_eq!(chosen(&mut window, entry).as_deref(), Some("one\ntwo\n"));

    // Also when the log is what Ctrl+C copies.
    select_log(&mut window);
    window.tell(Message::ShowMenu(Menu::Cell {
        tab,
        row: 1,
        col: 0,
    }));
    assert!(window.app.log_view.selection.is_some());
    assert_eq!(chosen(&mut window, entry).as_deref(), Some("one\ntwo\n"));
}

#[test]
fn a_right_click_outside_the_log_ends_its_selection() {
    let (mut window, _) = rows_and_log();
    right_click(&mut window, "Bob");
    window.tell(Message::CloseMenu);
    assert_eq!(copied_rows(&mut window).as_deref(), Some("Bob\n"));

    // In the log itself it stays.
    select_log(&mut window);
    right_click(&mut window, "Connected to acc");
    assert_eq!(copied(&mut window).as_deref(), Some("Connected"));
}
