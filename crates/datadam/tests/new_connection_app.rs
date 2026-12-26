//! Every way to make a new connection offers every type of server.

use datadam::app::{App, Menu, Message, OpenMenu};
use datadam_core::domain::DriverKind;
use iced::Point;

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
            let label = format!("+ New {} connection", kind.label());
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

#[test]
fn the_menus_offer_every_type() {
    for kind in DriverKind::ALL {
        for (menu, label) in [
            (Menu::File, format!("New {} connection…", kind.label())),
            (Menu::NewConnection, kind.label().to_string()),
        ] {
            let mut app = app();
            app.menu = Some(OpenMenu {
                menu,
                at: Point::new(100.0, 100.0),
                opened: std::time::Instant::now(),
            });
            click(&mut app, WINDOW, &label);
            assert_eq!(app.dialog.as_ref().expect("dialog").cfg.driver, kind);
        }
    }
}

#[test]
fn the_dialog_switches_to_postgres() {
    let mut app = app();
    click(&mut app, WINDOW, "+ New MySQL connection");
    click(&mut app, WINDOW, "PostgreSQL");
    let cfg = &app.dialog.as_ref().expect("dialog").cfg;
    assert_eq!(cfg.driver, DriverKind::Postgres);
    assert_eq!(cfg.user, "postgres");
}
