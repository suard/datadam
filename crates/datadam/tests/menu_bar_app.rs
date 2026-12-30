//! The menu bar: going from one open menu to another, closing it, and choosing
//! an entry by dragging.

mod window;

use datadam::app::{Menu, ThemeChoice};
use iced::keyboard::key::Named;
use iced::{Event, Point, mouse};
use window::{Window, app_with};

const TITLES: [(&str, Menu); 4] = [
    ("File", Menu::File),
    ("SQL", Menu::Sql),
    ("View", Menu::View),
    ("Help", Menu::Help),
];

fn window() -> Window {
    let mut app = app_with(datadam_core::testing::ports());
    app.motion.enabled = false;
    Window::new(app, (1280.0, 800.0))
}

/// With this menu open.
fn with_open(title: &str) -> Window {
    let mut window = window();
    window.click(title);
    window
}

fn open(window: &Window) -> Option<Menu> {
    window.app.menu.as_ref().map(|open| open.menu.clone())
}

fn button(window: &mut Window, press: bool) {
    let button = mouse::Button::Left;
    window.send(vec![Event::Mouse(if press {
        mouse::Event::ButtonPressed(button)
    } else {
        mouse::Event::ButtonReleased(button)
    })]);
}

#[test]
fn an_open_menu_follows_the_mouse_along_the_bar() {
    let mut window = with_open("File");
    for (title, menu) in TITLES.iter().chain(TITLES.iter().rev()) {
        window.hover(title);
        assert_eq!(open(&window).as_ref(), Some(menu));
        // It opens below its own title.
        let at = window.app.menu.as_ref().unwrap().at;
        let label = window.bounds(title).unwrap();
        assert!(at.x <= label.x && label.x < at.x + 64.0, "{title}: {at:?}");
    }
    // In the bar, but not on a title.
    window.move_to(Point::new(700.0, 16.0));
    assert_eq!(open(&window), Some(Menu::File));
}

#[test]
fn the_mouse_alone_opens_nothing() {
    let mut window = window();
    for (title, _) in TITLES {
        window.hover(title);
        assert_eq!(open(&window), None, "{title}");
    }
}

#[test]
fn a_click_on_the_open_title_closes_it() {
    for (title, menu) in TITLES {
        let mut window = with_open(title);
        assert_eq!(open(&window), Some(menu.clone()));
        window.click(title);
        assert_eq!(open(&window), None, "{title}");
        window.click(title);
        assert_eq!(open(&window), Some(menu));
    }
}

#[test]
fn a_click_next_to_the_titles_closes_it() {
    for at in [Point::new(700.0, 16.0), Point::new(700.0, 400.0)] {
        let mut window = with_open("View");
        window.click_at(at);
        assert_eq!(open(&window), None, "{at:?}");
    }
}

#[test]
fn another_menu_closes_the_submenu() {
    let mut window = with_open("File");
    window.hover("New connection");
    assert!(window.shows("PostgreSQL"));
    window.hover("View");
    assert!(window.shows("Dark theme") && !window.shows("PostgreSQL"));
    window.hover("File");
    assert!(!window.shows("PostgreSQL"));
}

#[test]
fn an_entry_works_after_going_to_its_menu() {
    let mut window = with_open("File");
    window.hover("View");
    window.click("Dark theme");
    assert_eq!(window.app.theme, ThemeChoice::Dark);
    assert_eq!(open(&window), None);
}

#[test]
fn a_press_can_be_dragged_to_an_entry() {
    let mut window = window();
    window.hover("File");
    button(&mut window, true);
    assert_eq!(open(&window), Some(Menu::File));
    window.hover("View");
    window.hover("Dark theme");
    assert_eq!(window.app.theme, ThemeChoice::System);
    button(&mut window, false);
    assert_eq!(window.app.theme, ThemeChoice::Dark);
    assert_eq!(open(&window), None);
}

#[test]
fn a_click_on_an_entry_counts_once() {
    let mut window = with_open("View");
    let before = window.app.motion.enabled;
    window.click("Animations");
    assert_eq!(window.app.motion.enabled, !before);
}

#[test]
fn left_and_right_go_to_the_menu_next_to_it() {
    let mut window = with_open("File");
    for (_, menu) in TITLES.iter().cycle().skip(1).take(4) {
        window.key(Named::ArrowRight);
        // The first entry of File leads to a submenu, but Right went to it.
        assert_eq!(open(&window).as_ref(), Some(menu));
    }
    for (_, menu) in TITLES.iter().rev().take(3) {
        window.key(Named::ArrowLeft);
        assert_eq!(open(&window).as_ref(), Some(menu));
    }
}

#[test]
fn a_menu_opened_with_a_key_starts_at_its_first_entry() {
    let mut window = with_open("Help");
    window.key(Named::ArrowDown);
    window.key(Named::ArrowDown);
    window.key(Named::ArrowLeft);
    assert_eq!(open(&window), Some(Menu::View));
    window.key(Named::ArrowDown);
    window.key(Named::Enter);
    assert_eq!(window.app.theme, ThemeChoice::Light);
}

#[test]
fn right_goes_on_from_a_submenu_and_left_only_closes_it() {
    let mut window = with_open("File");
    window.key(Named::ArrowDown);
    window.key(Named::ArrowRight);
    assert!(window.shows("PostgreSQL"));
    window.key(Named::ArrowLeft);
    assert!(!window.shows("PostgreSQL"));
    assert_eq!(open(&window), Some(Menu::File));
    window.key(Named::ArrowRight);
    window.key(Named::ArrowRight);
    assert_eq!(open(&window), Some(Menu::Sql));
}

#[test]
fn left_and_right_do_nothing_in_another_menu() {
    let mut window = window();
    window.click("+");
    window.key(Named::ArrowRight);
    window.key(Named::ArrowLeft);
    window.hover("View");
    assert_eq!(open(&window), Some(Menu::NewConnection));
}
