//! Scrolling through text that the font of the app lacks, such as emoji. This
//! has one test: the shaped words are shared by the whole process.

mod window;

use datadam::app::{Action, Message};
use datadam::ui::style;
use datadam_core::domain::{Cell, DriverKind, ResultSet};
use datadam_core::testing::column_meta;
use iced::advanced::graphics::text::{cosmic_text, font_system, to_attributes};
use iced::{Event, Point, mouse};
use window::{Window, app_with, connected, query_done};

const EMOJI: &str = "😀";

fn window() -> Window {
    let mut app = app_with(datadam_core::testing::ports());
    app.motion.enabled = false;
    let conn = connected(&mut app, DriverKind::MySql);
    let _ = app.update(Message::Do(Action::OpenSql {
        conn,
        database: None,
        sql: "SELECT 1".into(),
    }));
    let tab = app.active_tab.unwrap();
    // The emoji is only far below what shows at first.
    let row = |i| vec![Cell::Text(if i < 100 { "x" } else { EMOJI }.into())];
    let result = ResultSet {
        columns: vec![column_meta("value", "text")],
        rows: (0..300).map(row).collect::<Vec<_>>().into(),
        ..ResultSet::default()
    };
    let _ = app.update(query_done(tab, "SELECT 1", Ok(vec![result])));
    Window::new(app, (1200.0, 700.0))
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
    let mut window = window();
    window.move_to(Point::new(800.0, 550.0));
    assert!(!is_kept(EMOJI));

    let delta = mouse::ScrollDelta::Pixels { x: 0.0, y: -4000.0 };
    window.send(vec![Event::Mouse(mouse::Event::WheelScrolled { delta })]);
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
