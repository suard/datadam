//! The questions before something that loses or changes data: how they look,
//! and how they work with the keyboard.

mod window;

use datadam::app::{Action, App, Message};
use datadam::worker::Response;
use datadam_core::domain::{ConnId, ConnectionConfig, ConnectionMode, DriverKind, ServerInfo};
use iced::Theme;
use window::Window;

const SIZE: (f32, f32) = (1280.0, 800.0);

/// A connected app, and its connection.
fn connected(name: &str) -> (App, ConnId) {
    let mut app = App::new(datadam_core::testing::ports());
    app.motion.enabled = false;
    let mut connection = ConnectionConfig::new(DriverKind::MariaDb);
    connection.name = name.into();
    connection.password = "secret".into();
    let id = connection.id;
    app.config.upsert(connection);
    let info = ServerInfo {
        version: "11.4.5-MariaDB".into(),
        flavor: DriverKind::MariaDb,
    };
    let _ = app.update(Message::Worker(Response::Connected(id, Ok(info))));
    (app, id)
}

/// Opens a SQL tab with a transaction in it.
fn open_transaction(app: &mut App, conn: ConnId) -> u64 {
    let sql = "UPDATE t SET a = 1 WHERE id = 1";
    let _ = app.update(Message::Do(Action::OpenSql {
        conn,
        database: None,
        sql: sql.into(),
    }));
    let tab = app.active_tab.unwrap();
    let _ = app.update(Message::Run { tab, script: true });
    finish(app, tab, sql, true);
    tab
}

/// The server's answer to a run.
fn finish(app: &mut App, tab: u64, sql: &str, in_transaction: bool) {
    let _ = app.update(Message::Worker(Response::QueryDone {
        tab,
        sql: sql.into(),
        result: Ok(vec![]),
        lost_session: false,
        in_transaction: Some(in_transaction),
    }));
}

/// The contrast between a text and what is behind it, as it is drawn.
fn contrast(window: &mut Window, theme: &Theme, label: &str) -> f32 {
    let mut bounds = window.bounds(label).expect("the text");
    // Not the ⚠ in front of it, which can be a picture.
    bounds.x += 24.0;
    bounds.width -= 24.0;
    let mut pixels = window.pixels(theme, 3.0).part(bounds);
    pixels.sort_unstable();
    let behind = *pixels
        .chunk_by(|a, b| a == b)
        .max_by_key(|same| same.len())
        .and_then(|same| same.first())
        .unwrap();
    let color = |[r, g, b]: [u8; 3]| iced::Color::from_rgb8(r, g, b);
    let pixels = pixels.into_iter();
    pixels
        .map(|pixel| color(pixel).relative_contrast(color(behind)))
        .fold(0.0, f32::max)
}

#[test]
fn an_orange_warning_is_readable() {
    let (mut discard, conn) = connected("Shop");
    open_transaction(&mut discard, conn);
    let _ = discard.update(Message::Do(Action::Disconnect(conn)));

    let (mut run, conn) = connected("Shop");
    let mut cautious = run.config.get(conn).unwrap().clone();
    cautious.mode = ConnectionMode::Cautious;
    run.config.upsert(cautious);
    let sql = "UPDATE t SET a = 1";
    let _ = run.update(Message::Do(Action::OpenSql {
        conn,
        database: None,
        sql: sql.into(),
    }));
    let tab = run.active_tab.unwrap();
    let _ = run.update(Message::Run { tab, script: true });

    for (app, warning) in [
        (
            discard,
            "⚠ A transaction is still open. Its changes are lost unless you commit first.",
        ),
        (run, "⚠ You are about to change data on Shop."),
    ] {
        let mut window = Window::new(app, SIZE);
        for theme in [Theme::Light, Theme::Dark] {
            let contrast = contrast(&mut window, &theme, warning);
            assert!(contrast >= 4.5, "{warning} in {theme}: {contrast}");
        }
    }
}
