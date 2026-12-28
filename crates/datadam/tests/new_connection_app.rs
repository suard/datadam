//! Every way to make a new connection offers every type of server.

use datadam::app::{App, Menu, Message};
use datadam_core::domain::{ConnectionConfig, ConnectionMode, DriverKind};
use iced::advanced::renderer::Headless;
use iced::keyboard::key::Named;
use iced::{Event, Point, Rectangle, Size, mouse};
use iced_test::core::clipboard;
use iced_test::futures::futures::executor::block_on;
use iced_test::runtime::user_interface::{Cache, UserInterface};

/// Without animations: a dialog that is still moving in would miss a click.
fn app() -> App {
    let mut app = App::new(datadam_core::testing::ports());
    app.motion.enabled = false;
    app
}

/// Clicks `label` in a window of this size and handles what it sends.
fn click(app: &mut App, size: (f32, f32), label: &str) {
    let mut ui = iced_test::Simulator::with_size(datadam::ui::style::settings(), size, app.view());
    ui.click(label)
        .unwrap_or_else(|e| panic!("{label} at {size:?}: {e}"));
    let messages: Vec<Message> = ui.into_messages().collect();
    for message in messages {
        let _ = app.update(message);
    }
}

const WINDOW: (f32, f32) = (1280.0, 800.0);
/// The smallest window `main.rs` allows.
const SMALLEST: (f32, f32) = (800.0, 500.0);

#[test]
fn the_welcome_screen_offers_every_type_in_any_window() {
    for size in [WINDOW, SMALLEST] {
        for kind in DriverKind::ALL {
            let label = format!("New {} connection", kind.label());
            let mut app = app();
            let mut ui =
                iced_test::Simulator::with_size(datadam::ui::style::settings(), size, app.view());
            let target = ui.find(label.as_str()).expect("a button");
            let (all, seen) = (target.bounds(), target.visible_bounds());
            drop(ui);
            let seen = seen.expect("on screen");
            assert!(
                (all.width - seen.width).abs() < 0.1 && (all.height - seen.height).abs() < 0.1,
                "{label} is cut off at {size:?}: {all:?}, visible {seen:?}"
            );
            // One line: the label is not squeezed.
            assert!(all.height < 30.0, "{label} wraps at {size:?}: {all:?}");
            click(&mut app, size, &label);
            assert_eq!(app.dialog.as_ref().expect("dialog").cfg.driver, kind);
        }
    }
}

/// A window that keeps the widget state (hover, focus) between events, as the
/// real one does, and handles every message.
struct Window {
    app: App,
    size: Size,
    cache: Cache,
    renderer: iced::Renderer,
    cursor: mouse::Cursor,
}

impl Window {
    fn new(app: App, size: (f32, f32)) -> Self {
        let renderer = block_on(<iced::Renderer as Headless>::new(
            iced::Font::DEFAULT,
            14.0.into(),
            None,
        ));
        let mut window = Self {
            app,
            size: size.into(),
            cache: Cache::default(),
            renderer: renderer.expect("a headless renderer"),
            cursor: mouse::Cursor::Unavailable,
        };
        // The app knows the size of its window from the first frame on.
        window.move_to(Point::ORIGIN);
        window
    }

    /// With the File menu open.
    fn file() -> Self {
        let mut window = Self::new(app(), WINDOW);
        window.click("File");
        window
    }

    fn send(&mut self, events: Vec<Event>) {
        for event in events {
            let mut ui = UserInterface::build(
                self.app.view(),
                self.size,
                std::mem::take(&mut self.cache),
                &mut self.renderer,
            );
            let mut messages = Vec::new();
            let _ = ui.update(
                &[event],
                self.cursor,
                &mut self.renderer,
                &mut clipboard::Null,
                &mut messages,
            );
            self.cache = ui.into_cache();
            for message in messages {
                let _ = self.app.update(message);
            }
        }
    }

    fn bounds(&self, label: &str) -> Option<Rectangle> {
        let settings = datadam::ui::style::settings();
        let mut ui = iced_test::Simulator::with_size(settings, self.size, self.app.view());
        ui.find(label).ok().map(|found| found.bounds())
    }

    fn shows(&self, label: &str) -> bool {
        self.bounds(label).is_some()
    }

    fn move_to(&mut self, position: Point) {
        self.cursor = mouse::Cursor::Available(position);
        self.send(vec![Event::Mouse(mouse::Event::CursorMoved { position })]);
    }

    fn hover(&mut self, label: &str) {
        let bounds = self.bounds(label).unwrap_or_else(|| panic!("no {label}"));
        self.move_to(bounds.center());
    }

    fn click(&mut self, label: &str) {
        self.hover(label);
        self.send(iced_test::simulator::click().collect());
    }

    fn key(&mut self, key: Named) {
        self.send(iced_test::simulator::tap_key(key, None).collect());
    }

    /// Whether the menu entry with this label, in a menu that starts at `x`,
    /// has the focus ring: looks for its colour at the right edge.
    fn has_ring(&mut self, label: &str, x: f32) -> bool {
        let y = self.bounds(label).expect("the entry").center_y() as usize;
        let mut ui = UserInterface::build(
            self.app.view(),
            self.size,
            std::mem::take(&mut self.cache),
            &mut self.renderer,
        );
        let theme = iced::Theme::Light;
        let text_color = theme.palette().text;
        let style = iced::advanced::renderer::Style { text_color };
        ui.draw(
            &mut self.renderer,
            &theme,
            &style,
            mouse::Cursor::Unavailable,
        );
        self.cache = ui.into_cache();
        let size = Size::new(self.size.width as u32, self.size.height as u32);
        let pixels = self.renderer.screenshot(size, 1.0, iced::Color::WHITE);
        let ring = theme.palette().primary.into_rgba8();
        (0..6).any(|dx| {
            let at = (y * size.width as usize + x as usize + 255 + dx) * 4;
            (0..3).all(|i| pixels[at + i].abs_diff(ring[i]) < 40)
        })
    }

    fn submenu_is_open(&self) -> bool {
        let shown = DriverKind::ALL.map(|kind| self.shows(kind.label()));
        assert!(shown.iter().all(|s| *s == shown[0]), "{shown:?}");
        shown[0]
    }

    fn new_connection(&self) -> Option<DriverKind> {
        self.app.dialog.as_ref().map(|d| d.cfg.driver)
    }
}

#[test]
fn the_file_menu_offers_every_type_in_a_submenu() {
    for kind in DriverKind::ALL {
        let mut window = Window::file();
        assert!(!window.submenu_is_open());
        window.hover("New connection");
        assert!(window.submenu_is_open());
        window.click(kind.label());
        assert_eq!(window.new_connection(), Some(kind));
        assert!(window.app.menu.is_none());
    }
}

#[test]
fn the_plus_opens_the_list_of_types() {
    for kind in DriverKind::ALL {
        let mut window = Window::new(app(), WINDOW);
        window.click("+");
        assert!(window.submenu_is_open());
        assert!(!window.shows("New connection"));
        window.click(kind.label());
        assert_eq!(window.new_connection(), Some(kind));
    }
}

#[test]
fn a_click_opens_the_submenu_too() {
    let mut window = Window::file();
    window.click("New connection");
    assert!(window.submenu_is_open());
    // Closed with the keyboard, while the mouse is still on it.
    window.key(Named::ArrowLeft);
    assert!(!window.submenu_is_open());
    window.click("New connection");
    assert!(window.submenu_is_open());
}

#[test]
fn passing_over_quit_keeps_the_submenu_open() {
    let mut window = Window::file();
    window.hover("New connection");
    window.hover("Quit");
    assert!(window.submenu_is_open());
    window.click("PostgreSQL");
    assert_eq!(window.new_connection(), Some(DriverKind::Postgres));
}

#[test]
fn a_click_next_to_the_submenu_closes_everything() {
    let mut window = Window::file();
    window.hover("New connection");
    window.move_to(Point::new(1000.0, 700.0));
    assert!(window.submenu_is_open());
    window.send(iced_test::simulator::click().collect());
    assert!(window.app.menu.is_none());
    assert!(!window.submenu_is_open());
}

#[test]
fn the_keyboard_opens_the_submenu_and_chooses() {
    for open in [Named::Enter, Named::ArrowRight] {
        for (downs, kind) in DriverKind::ALL.into_iter().enumerate() {
            let mut window = Window::file();
            window.key(Named::ArrowDown);
            window.key(open);
            assert!(window.submenu_is_open(), "{open:?}");
            // The first type has the focus already.
            for _ in 0..downs {
                window.key(Named::ArrowDown);
            }
            window.key(Named::Enter);
            assert_eq!(window.new_connection(), Some(kind), "{open:?}");
        }
    }
}

#[test]
fn left_closes_only_the_submenu_and_goes_back_to_its_entry() {
    let mut window = Window::file();
    window.key(Named::ArrowDown);
    window.key(Named::ArrowRight);
    window.key(Named::ArrowDown);
    window.key(Named::ArrowLeft);
    assert!(!window.submenu_is_open());
    assert!(window.shows("Quit"));
    // Once more does nothing, and Right opens it at the top again.
    window.key(Named::ArrowLeft);
    window.key(Named::ArrowRight);
    assert!(window.submenu_is_open());
    window.key(Named::Enter);
    assert_eq!(window.new_connection(), Some(DriverKind::MySql));
}

#[test]
fn the_keyboard_goes_on_in_a_submenu_the_mouse_opened() {
    for enter in [Named::ArrowRight, Named::Enter, Named::ArrowDown] {
        let mut window = Window::file();
        window.hover("New connection");
        window.key(enter);
        assert_eq!(window.new_connection(), None, "{enter:?}");
        window.key(Named::Enter);
        assert_eq!(
            window.new_connection(),
            Some(DriverKind::MySql),
            "{enter:?}"
        );
    }
}

#[test]
fn escape_closes_the_whole_menu() {
    let mut window = Window::file();
    window.hover("New connection");
    let _ = window.app.update(Message::Escape);
    assert!(window.app.menu.is_none());
    assert!(!window.shows("Quit") && !window.submenu_is_open());
}

#[test]
fn the_submenu_stays_inside_the_window() {
    // Where the menu opens, and whether its submenu is then on the left.
    let corners = [
        (WINDOW, Point::new(0.0, 32.0), false),
        (WINDOW, Point::new(1270.0, 32.0), true),
        (WINDOW, Point::new(1270.0, 790.0), true),
        (SMALLEST, Point::new(0.0, 490.0), false),
        (SMALLEST, Point::new(790.0, 490.0), true),
    ];
    for (size, at, left) in corners {
        let mut window = Window::new(app(), size);
        let _ = window.app.update(Message::ShowMenuAt(Menu::File, at));
        window.hover("New connection");
        let entry = window.bounds("New connection").unwrap();
        for kind in DriverKind::ALL {
            let label = window
                .bounds(kind.label())
                .unwrap_or_else(|| panic!("no {kind:?} at {at:?} in {size:?}, entry {entry:?}"));
            assert_eq!(label.x < entry.x, left, "{kind:?} at {at:?}: {label:?}");
            assert!(
                label.x >= 0.0
                    && label.x + label.width <= size.0
                    && label.y >= 0.0
                    && label.y + label.height <= size.1,
                "{kind:?} at {at:?}: {label:?}"
            );
            // It does not cover the menu it belongs to.
            assert!(!label.intersects(&entry));
        }
        window.click("PostgreSQL");
        assert_eq!(window.new_connection(), Some(DriverKind::Postgres));
    }
}

#[test]
fn the_navigator_shows_the_type_as_an_icon() {
    for (kind, letters) in [
        (DriverKind::MySql, "My"),
        (DriverKind::MariaDb, "Ma"),
        (DriverKind::Postgres, "Pg"),
    ] {
        let mut app = app();
        let mut connection = ConnectionConfig::new(kind);
        connection.name = "shop".into();
        app.config.upsert(connection);
        let window = Window::new(app, WINDOW);
        assert!(window.shows(letters) && !window.shows(kind.label()));
    }
}

#[test]
fn a_long_name_stays_on_its_row_and_keeps_the_mark_visible() {
    let names = [
        "orders@db-eu.example.org",
        "Shop production EU west 1",
        "Shop production EU west 1, the replica for the monthly reports",
    ];
    for size in [WINDOW, SMALLEST] {
        for name in names {
            for (mode, mark) in [
                (ConnectionMode::Normal, None),
                (ConnectionMode::Cautious, Some("⚠")),
                (ConnectionMode::ReadOnly, Some("🔒")),
            ] {
                let mut app = app();
                let mut connection = ConnectionConfig::new(DriverKind::Postgres);
                connection.name = name.into();
                connection.mode = mode;
                app.config.upsert(connection);
                let settings = datadam::ui::style::settings();
                let mut ui = iced_test::Simulator::with_size(settings, size, app.view());
                let shown = ui.find(name).expect("the name").bounds();
                // A row is 24 high; two lines do not fit.
                assert!(shown.height < 24.0, "{name} at {size:?}: {shown:?}");
                let Some(mark) = mark else { continue };
                let mark = ui.find(mark).expect("the mark");
                let (all, seen) = (mark.bounds(), mark.visible_bounds());
                let seen = seen.expect("the mark is on screen");
                // Without an emoji font the mark is a box less than 8 wide.
                assert!(all.width > 4.0 && (all.width - seen.width).abs() < 0.1);
                assert!(all.x + all.width <= shown.x, "{name} at {size:?}");
            }
        }
    }
}

#[test]
fn only_the_submenu_shows_the_focus_while_it_is_open() {
    let mut window = Window::file();
    window.key(Named::ArrowDown);
    window.key(Named::ArrowDown);
    assert!(window.has_ring("Quit", 4.0));
    window.hover("New connection");
    window.key(Named::Enter);
    assert!(window.has_ring("MySQL", 264.0));
    assert!(!window.has_ring("Quit", 4.0));
    // Back in the File menu the ring is there again.
    window.key(Named::ArrowLeft);
    assert!(window.has_ring("Quit", 4.0));
}

#[test]
fn the_dialog_switches_to_postgres() {
    let mut app = app();
    click(&mut app, WINDOW, "New MySQL connection");
    click(&mut app, WINDOW, "PostgreSQL");
    let cfg = &app.dialog.as_ref().expect("dialog").cfg;
    assert_eq!(cfg.driver, DriverKind::Postgres);
    assert_eq!(cfg.user, "postgres");
}
