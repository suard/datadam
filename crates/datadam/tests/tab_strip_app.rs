//! The tabs when they do not fit: the scrollbar, the fades, the wheel, and
//! keeping the active one in view.

mod window;

use datadam::app::{Action, Message};
use datadam_core::domain::{ConnectionConfig, DriverKind};
use std::time::{Duration, Instant};

use iced::{Event, Point, Rectangle, Theme, mouse};
use window::{Window, app_with};

const THEMES: [Theme; 2] = [Theme::Light, Theme::Dark];

/// The last of the tabs is the active one.
fn window(tabs: usize) -> Window {
    let mut app = app_with(datadam_core::testing::ports());
    app.motion.enabled = false;
    let mut c = ConnectionConfig::new(DriverKind::MySql);
    c.name = "Shop".into();
    c.password = "secret".into();
    let conn = c.id;
    app.config.upsert(c);
    for i in 0..tabs {
        let _ = app.update(Message::Do(Action::OpenSql {
            conn,
            database: None,
            sql: String::new(),
        }));
        // Not the "SQL" of the menu.
        app.tabs[i].title = format!("Script {i}");
    }
    Window::new(app, (1000.0, 700.0))
}

fn title(window: &Window, at: usize) -> String {
    window.app.tabs[at].title.clone()
}

/// The part of the title of a tab that is in view.
fn seen(window: &mut Window, at: usize) -> Option<Rectangle> {
    let title = title(window, at);
    window.visible(&title)
}

/// The strip with the scrollbar, which starts right below the border of the pane.
fn strip(window: &mut Window) -> Rectangle {
    let last = window.app.tabs.len() - 1;
    let at = (0..=last).find_map(|i| seen(window, i)).expect("a tab");
    let line = window.visible("Log").expect("the log");
    let top = 32.0 + 1.0;
    assert!(at.y > top + 7.0, "the tabs are below the strip");
    Rectangle::new(
        Point::new(line.x, top),
        iced::Size::new(window.size.width - line.x - 6.0, 7.0),
    )
}

/// Where the thumb starts and ends, in points.
fn thumb(window: &mut Window, theme: &Theme) -> Option<(f32, f32)> {
    thumb_at(window, theme, Instant::now()).map(|(start, end, _)| (start, end))
}

/// The same in the frame at `now`, with the colour.
fn thumb_at(window: &mut Window, theme: &Theme, now: Instant) -> Option<(f32, f32, [u8; 3])> {
    let strip = strip(window);
    let pixels = window.pixels_at(theme, 1.0, now);
    let row = |y: f32| {
        pixels.part(Rectangle {
            y: strip.y + y,
            height: 1.0,
            ..strip
        })
    };
    let background = row(4.0)[0];
    assert!(row(2.0).iter().all(|p| *p == background), "2 px high");
    let drawn = |p: &[u8; 3]| *p != background;
    let row = row(0.0);
    let first = row.iter().position(drawn)?;
    let last = row.iter().rposition(drawn)?;
    let color = row[(first + last) / 2];
    Some((strip.x + first as f32, strip.x + last as f32 + 1.0, color))
}

fn wheel(window: &mut Window, lines: f32) {
    window.send(vec![Event::Mouse(mouse::Event::WheelScrolled {
        delta: mouse::ScrollDelta::Lines { x: 0.0, y: lines },
    })]);
}

fn over_tabs(window: &mut Window) {
    let strip = strip(window);
    window.move_to(strip.center() + iced::Vector::new(0.0, 20.0));
}

fn activate(window: &mut Window, at: usize) {
    let id = window.app.tabs[at].id;
    let _ = window.app.update(Message::Do(Action::ActivateTab(id)));
}

#[test]
fn the_scrollbar_is_there_only_when_the_tabs_do_not_fit() {
    for theme in THEMES {
        let mut few = window(2);
        over_tabs(&mut few);
        assert_eq!(thumb(&mut few, &theme), None);
        let mut many = window(12);
        over_tabs(&mut many);
        let (start, end) = thumb(&mut many, &theme).expect("a scrollbar");
        let strip = strip(&mut many);
        assert!(start > strip.x + 50.0, "at the end: {start}");
        assert!((end - strip.x - strip.width).abs() <= 1.0, "{end}");
    }
}

#[test]
fn the_active_tab_comes_into_view() {
    let mut window = window(12);
    assert!(seen(&mut window, 11).is_some(), "a new tab");
    assert_eq!(seen(&mut window, 0), None);
    activate(&mut window, 0);
    assert!(seen(&mut window, 0).is_some());
    assert_eq!(seen(&mut window, 11), None);
}

#[test]
fn the_wheel_scrolls_the_tabs_and_they_stay_there() {
    let mut window = window(12);
    over_tabs(&mut window);
    wheel(&mut window, 100.0);
    assert!(seen(&mut window, 0).is_some());
    // The next frame does not go back to the active tab.
    let _ = window.app.update(Message::Frame(std::time::Instant::now()));
    assert!(seen(&mut window, 0).is_some());
    assert_eq!(seen(&mut window, 11), None);
    wheel(&mut window, -100.0);
    assert!(seen(&mut window, 11).is_some());
}

#[test]
fn tabs_that_fit_do_not_scroll() {
    let mut window = window(2);
    let before = seen(&mut window, 0);
    over_tabs(&mut window);
    wheel(&mut window, -5.0);
    let strip = strip(&mut window);
    window.click_at(strip.center());
    assert_eq!(seen(&mut window, 0), before);
}

#[test]
fn the_scrollbar_can_be_dragged() {
    let mut window = window(12);
    let strip = strip(&mut window);
    let (start, _) = thumb(&mut window, &Theme::Light).unwrap();
    // At the lower edge of the strip, below the line itself.
    window.move_to(Point::new(start + 10.0, strip.y + 5.0));
    let press = mouse::Event::ButtonPressed(mouse::Button::Left);
    window.send(vec![Event::Mouse(press)]);
    // Also when the mouse leaves the strip.
    window.move_to(Point::new(strip.x + 10.0, 400.0));
    assert!(seen(&mut window, 0).is_some());
    let (first, _) = thumb(&mut window, &Theme::Light).unwrap();
    assert!((first - strip.x).abs() <= 1.0, "{first}");
    let release = mouse::Event::ButtonReleased(mouse::Button::Left);
    window.send(vec![Event::Mouse(release)]);
    window.move_to(Point::new(strip.x + 500.0, 400.0));
    assert!(seen(&mut window, 0).is_some(), "the mouse let go of it");
}

#[test]
fn an_end_fades_when_there_are_more_tabs_behind_it() {
    for theme in THEMES {
        let mut window = window(12);
        let strip = strip(&mut window);
        // In the active tab, which is filled, so that a fade shows on it.
        let ends = |window: &mut Window| {
            let pixels = window.pixels(&theme, 1.0);
            let y = strip.y as usize + 12;
            let right = (strip.x + strip.width) as usize;
            let at = |x| pixels.at(x, y);
            let left = strip.x as usize;
            [
                (at(left + 3), at(left + 40)),
                (at(right - 4), at(right - 40)),
            ]
        };
        // At its last tab: nothing hidden at the right.
        let [_, (edge, inside)] = ends(&mut window);
        assert_eq!(edge, inside, "{theme}: no fade at the right");
        // The first one is active, and then half out of view.
        activate(&mut window, 0);
        let [(edge, inside), _] = ends(&mut window);
        assert_eq!(edge, inside, "{theme}: no fade at the left");
        over_tabs(&mut window);
        wheel(&mut window, -1.0);
        let [(edge, inside), _] = ends(&mut window);
        assert_ne!(edge, inside, "{theme}: a fade at the left");
    }
}

#[test]
fn only_the_active_tab_has_a_border() {
    use datadam::ui::style;
    use iced::widget::button::Status;
    for theme in THEMES {
        for status in [Status::Active, Status::Hovered, Status::Pressed] {
            assert_eq!(style::tab(false)(&theme, status).border.color.a, 0.0);
            assert_eq!(style::tab(true)(&theme, status).border.color.a, 1.0);
        }
    }
}

#[test]
fn the_close_button_is_muted_until_the_mouse_is_over_the_tab() {
    let mut window = window(2);
    let darkest = |window: &mut Window| {
        let close = window.visible("✕").unwrap();
        let pixels = window.pixels(&Theme::Light, 2.0).part(close);
        pixels.iter().map(|p| p[0]).min().unwrap()
    };
    let muted = darkest(&mut window);
    let title = title(&window, 0);
    window.hover(&title);
    assert!(darkest(&mut window) + 40 < muted);
}

const AWAY: Point = Point::new(600.0, 400.0);

/// Whether the scrollbar is there, this long after `start`.
fn there(window: &mut Window, start: Instant, ms: u64) -> Option<[u8; 3]> {
    let at = start + Duration::from_millis(ms);
    thumb_at(window, &Theme::Light, at).map(|(.., color)| color)
}

#[test]
fn the_scrollbar_fades_in_and_out_with_the_mouse() {
    let mut window = window(12);
    window.app.motion.enabled = true;
    let start = Instant::now();
    window.move_to(AWAY);
    // Opening the last tab scrolled.
    there(&mut window, start, 0);
    there(&mut window, start, 2000);
    assert_eq!(there(&mut window, start, 3000), None);

    over_tabs(&mut window);
    assert_eq!(there(&mut window, start, 4000), None, "not at once");
    let half = there(&mut window, start, 4100).expect("on its way");
    let full = there(&mut window, start, 4300).expect("in view");
    assert!(half[0] > full[0], "{half:?} {full:?}");
    assert_eq!(there(&mut window, start, 9000), Some(full), "it stays");

    window.move_to(AWAY);
    there(&mut window, start, 10_000);
    let half = there(&mut window, start, 10_100).expect("on its way");
    assert!(half[0] > full[0]);
    assert_eq!(there(&mut window, start, 10_300), None);
}

#[test]
fn the_scrollbar_shows_for_a_moment_when_the_tabs_scroll() {
    let mut window = window(12);
    window.move_to(AWAY);
    let start = Instant::now();
    there(&mut window, start, 0);
    assert_eq!(there(&mut window, start, 2000), None);
    activate(&mut window, 0);
    assert!(there(&mut window, start, 3000).is_some());
    assert!(there(&mut window, start, 3900).is_some());
    assert_eq!(there(&mut window, start, 4100), None);
}

#[test]
fn the_close_button_gets_darker_under_the_mouse_on_every_tab() {
    for theme in THEMES {
        let mut window = window(2);
        for at in [0, 1] {
            let title = title(&window, at);
            let close = window.visible_all("✕")[at];
            // Next to the ✕ itself, in the button.
            let corner = Point::new(close.x - 2.0, close.center_y());
            let color = |window: &mut Window| {
                let pixels = window.pixels(&theme, 1.0);
                pixels.at(corner.x as usize, corner.y as usize)
            };
            window.hover(&title);
            let tab = color(&mut window);
            window.move_to(close.center());
            let button = color(&mut window);
            assert!(
                (0..3).all(|i| button[i] + 8 < tab[i]),
                "{theme}, tab {at}: {button:?} on {tab:?}"
            );
        }
    }
}

fn close(window: &mut Window, at: usize) {
    let id = window.app.tabs[at].id;
    let _ = window.app.update(Message::Do(Action::CloseTab(id)));
}

#[test]
fn the_active_tab_stays_in_view_when_tabs_before_it_close() {
    let mut window = window(20);
    activate(&mut window, 10);
    let before = seen(&mut window, 10).expect("the active tab").width;
    for at in (6..10).rev() {
        close(&mut window, 0);
        let now = seen(&mut window, at).expect("it is still in view");
        assert_eq!(now.width, before, "all of its title");
    }
    // Several at once, before it is drawn again.
    for _ in 0..4 {
        close(&mut window, 0);
    }
    assert_eq!(seen(&mut window, 2).map(|s| s.width), Some(before));
}

#[test]
fn closing_a_tab_does_not_go_back_to_an_active_one_out_of_view() {
    let mut window = window(20);
    over_tabs(&mut window);
    wheel(&mut window, 100.0);
    let first = seen(&mut window, 0).unwrap();
    close(&mut window, 0);
    assert_eq!(seen(&mut window, 0).map(|s| s.x), Some(first.x));
    assert_eq!(seen(&mut window, 18), None);
}

#[test]
fn what_is_opened_again_comes_back_into_view() {
    let mut window = window(1);
    let conn = window.app.tabs[0].conn;
    let (database, table) = ("shop".to_string(), "orders".to_string());
    let open = [
        Action::OpenData {
            conn,
            database: database.clone(),
            table: table.clone(),
        },
        Action::OpenStructure {
            conn,
            database,
            table,
        },
    ];
    for action in &open {
        let _ = window.app.update(Message::Do(action.clone()));
    }
    for i in 3..15 {
        let _ = window.app.update(Message::Do(Action::OpenSql {
            conn,
            database: None,
            sql: String::new(),
        }));
        window.app.tabs[i].title = format!("Script {i}");
    }
    for (at, action) in [(1, &open[0]), (2, &open[1])] {
        window.app.tabs[at].title = format!("Table {at}");
        activate(&mut window, at);
        assert!(seen(&mut window, at).is_some());
        over_tabs(&mut window);
        wheel(&mut window, -100.0);
        assert_eq!(seen(&mut window, at), None);
        let _ = window.app.update(Message::Do(action.clone()));
        assert_eq!(window.app.tabs.len(), 15, "it was open already");
        assert!(seen(&mut window, at).is_some(), "{action:?}");
        // After that the user can go elsewhere again.
        wheel(&mut window, -100.0);
        assert_eq!(seen(&mut window, at), None);
    }
}
