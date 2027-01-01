//! Scrolling through text that the font of the app lacks, such as emoji.
//!
//! A program of its own, whose tests take turns: the shaped words and the fonts are
//! shared by the whole process, and every update of any app forgets old words.

mod window;

use std::sync::Mutex;

use datadam::app::{Action, Message};
use datadam::ui::style;
use datadam_core::domain::{Cell, DriverKind, ResultSet};
use datadam_core::testing::column_meta;
use iced::advanced::graphics::text::{cosmic_text, font_system, to_attributes};
use iced::{Event, Point, mouse};
use window::{Window, app_with, connected, query_done};

static ALONE: Mutex<()> = Mutex::new(());

const EMOJI: &str = "😀";

fn window(columns: usize, rows: Vec<Vec<Cell>>, size: (f32, f32)) -> Window {
    let mut app = app_with(datadam_core::testing::ports());
    app.motion.enabled = false;
    let conn = connected(&mut app, DriverKind::MySql);
    let _ = app.update(Message::Do(Action::OpenSql {
        conn,
        database: None,
        sql: "SELECT 1".into(),
    }));
    let tab = app.active_tab.unwrap();
    let result = ResultSet {
        columns: vec![column_meta("value", "text"); columns],
        rows: rows.into(),
        ..ResultSet::default()
    };
    let _ = app.update(query_done(tab, "SELECT 1", Ok(vec![result])));
    Window::new(app, size)
}

fn scroll(window: &mut Window, down: f32) {
    let delta = mouse::ScrollDelta::Pixels { x: 0.0, y: -down };
    window.send(vec![Event::Mouse(mouse::Event::WheelScrolled { delta })]);
    window.redraw();
}

fn is_kept(word: &str) -> bool {
    let key = cosmic_text::ShapeRunKey {
        text: word.into(),
        rtl: false,
        default_attrs: cosmic_text::AttrsOwned::new(&to_attributes(style::SANS)),
        attrs_spans: Vec::new(),
    };
    let mut fonts = font_system().write().unwrap();
    fonts.raw().shape_run_cache.get(&key).is_some()
}

/// Finding the font of an emoji is slow, so it is not done for each one in
/// view. What was scrolled past does not stay in memory, and neither does what
/// was shaped before a font was added.
#[test]
fn a_shaped_word_is_kept_only_while_it_is_in_use() {
    let _alone = ALONE.lock().unwrap_or_else(|e| e.into_inner());
    // The emoji is only far below what shows at first.
    let row = |i| vec![Cell::Text(if i < 100 { "x" } else { EMOJI }.into())];
    let mut window = window(1, (0..300).map(row).collect(), (1200.0, 700.0));
    window.move_to(Point::new(800.0, 550.0));
    assert!(!is_kept(EMOJI));

    scroll(&mut window, 4000.0);
    assert!(window.visible(EMOJI).is_some(), "scrolled to the emoji");
    assert!(is_kept(EMOJI), "the next one is not shaped again");

    let frame = || Message::Frame(std::time::Instant::now());
    let font = style::FONTS[0].to_vec();
    font_system().write().unwrap().load_font(font.into());
    let _ = window.app.update(frame());
    assert!(!is_kept(EMOJI), "the new font may have it");
    assert!(window.visible(EMOJI).is_some());
    assert!(is_kept(EMOJI), "shaped with the new font");

    for _ in 0..50 {
        let _ = window.app.update(frame());
    }
    assert!(!is_kept(EMOJI), "long after it was last shaped");
}

/// However much somebody scrolls through, only what is on the screen now and
/// just before stays in memory.
#[test]
fn a_hundred_thousand_values_do_not_stay_in_memory() {
    const COLUMNS: usize = 20;
    const ROWS: usize = 5_000;
    const STEP: usize = 40;
    let _alone = ALONE.lock().unwrap_or_else(|e| e.into_inner());
    // One word each, with a letter that has it shaped in full.
    let value = |row: usize, column: usize| format!("é{}", row * COLUMNS + column);
    let row = |r| (0..COLUMNS).map(|c| Cell::Text(value(r, c))).collect();
    let rows = (0..ROWS).map(row).collect();
    let mut window = window(COLUMNS, rows, (3000.0, 1900.0));
    window.move_to(Point::new(1500.0, 1500.0));
    let kept = |rows: std::ops::Range<usize>| {
        let values = rows.flat_map(|r| (0..COLUMNS).map(move |c| value(r, c)));
        values.filter(|v| is_kept(v)).count()
    };

    let mut seen = 0;
    for from in (0..ROWS).step_by(STEP) {
        window.redraw();
        seen += kept(from..from + STEP);
        scroll(&mut window, STEP as f32 * 24.0);
    }
    assert_eq!(seen, ROWS * COLUMNS, "all of them were on the screen");
    let after = kept(0..ROWS);
    assert!(after < 10_000, "{after} are still there after scrolling");

    for _ in 0..50 {
        let _ = window.app.update(Message::Frame(std::time::Instant::now()));
    }
    assert_eq!(kept(0..ROWS), 0, "long after they were last shaped");
}
