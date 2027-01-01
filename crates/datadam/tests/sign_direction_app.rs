//! Signs such as `<` point the other way in text that is read from right to
//! left. The shaped words that are kept must not mix that up between two texts.
//!
//! A program of its own: the kept words are shared by the whole process, and every
//! test of it starts without any.

mod window;

use std::sync::Mutex;

use datadam::app::{Action, Message};
use datadam::ui::tabs::editor_id;
use datadam_core::domain::{Cell, DriverKind, ResultSet};
use datadam_core::testing::column_meta;
use iced::advanced::graphics::text::{cosmic_text, font_system};
use iced::{Point, Rectangle, Size, Theme};
use iced_test::selector::Candidate;
use window::{Window, app_with, connected, query_done};

/// The kept words are shared by the whole process.
static ALONE: Mutex<()> = Mutex::new(());

const SIGNS: [&str; 4] = ["<", ">", "«", "->"];
/// Words in Hebrew and in Arabic.
const FROM_THE_RIGHT: [[&str; 2]; 2] = [["שלום", "עולם"], ["مرحبا", "سلام"]];
/// Says nothing about any sign.
const NOTHING: &str = "x";

/// Of an editor in iced.
const PADDING: f32 = 5.0;

/// Two texts below each other, and which one is looked at.
type Pair<'a> = ([&'a str; 2], usize);

/// What of a text is drawn otherwise when a text in the other direction with the
/// same sign is above or below it.
fn changed(draw: impl Fn(Pair<'_>) -> Vec<[u8; 3]>) -> Vec<String> {
    let mut changed = Vec::new();
    for sign in SIGNS {
        for [first, last] in FROM_THE_RIGHT {
            let left = format!("é: a {sign} 5");
            let right = format!("{first} {sign} {last}");
            for (text, other) in [(&*left, &*right), (&*right, &*left)] {
                let below = (([NOTHING, text], 1), ([other, text], 1));
                let above = (([text, NOTHING], 0), ([text, other], 0));
                for (place, (alone, beside)) in [("below", below), ("above", above)] {
                    let alone = draw(alone);
                    let ink = alone.iter().filter(|p| **p != alone[0]).count();
                    assert!(ink > 50, "{text} is in the picture");
                    if draw(beside) != alone {
                        changed.push(format!("{text} {place} {other}"));
                    }
                }
            }
        }
    }
    changed
}

fn window(sql: &str) -> (Window, u64) {
    // As if the app has just started.
    font_system().write().unwrap().raw().shape_run_cache = cosmic_text::ShapeRunCache::default();
    let mut app = app_with(datadam_core::testing::ports());
    app.motion.enabled = false;
    let conn = connected(&mut app, DriverKind::MySql);
    let _ = app.update(Message::Do(Action::OpenSql {
        conn,
        database: None,
        sql: sql.into(),
    }));
    let tab = app.active_tab.unwrap();
    (Window::new(app, (900.0, 500.0)), tab)
}

fn in_the_grid((texts, looked_at): Pair<'_>) -> Vec<[u8; 3]> {
    let (mut window, tab) = window("SELECT 1");
    // The last row makes the column as wide each time.
    let rows = [texts[0], texts[1], "a much longer value"];
    let rows = rows.map(|text| vec![Cell::Text(text.into())]);
    let result = ResultSet {
        columns: vec![column_meta("value", "VAR_STRING")],
        rows: rows.to_vec().into(),
        ..ResultSet::default()
    };
    let _ = window
        .app
        .update(query_done(tab, "SELECT 1", Ok(vec![result])));
    let pixels = window.pixels(&Theme::Dark, 2.0);
    let cell = window.visible(texts[looked_at]).expect("the value");
    pixels.part(Rectangle::new(cell.position(), Size::new(150.0, 18.0)))
}

fn in_the_editor((texts, looked_at): Pair<'_>) -> Vec<[u8; 3]> {
    let (mut window, tab) = window(&texts.join("\n"));
    let pixels = window.pixels(&Theme::Dark, 2.0);
    let id = editor_id(tab);
    let editor = window.select(move |candidate: Candidate<'_>| match candidate {
        Candidate::Focusable {
            id: found, bounds, ..
        } if found == Some(&id) => Some(bounds),
        _ => None,
    })[0];
    // The lines are 1.3 times as high as the text. The tails of Arabic letters
    // reach into the top of the next one.
    let top = editor.y + PADDING + looked_at as f32 * 18.2 + 2.0;
    // The whole width: text that is read from the right is at the right.
    let line = Point::new(editor.x + 20.0, top);
    pixels.part(Rectangle::new(line, Size::new(editor.width - 40.0, 15.0)))
}

/// `a < 5` never looks like `a > 5`.
#[test]
fn a_sign_in_the_grid_points_the_same_way_beside_other_text() {
    let _alone = ALONE.lock().unwrap_or_else(|e| e.into_inner());
    let changed = changed(in_the_grid);
    assert!(changed.is_empty(), "\n{}", changed.join("\n"));
}

#[test]
fn a_sign_in_the_editor_points_the_same_way_beside_other_text() {
    let _alone = ALONE.lock().unwrap_or_else(|e| e.into_inner());
    let changed = changed(in_the_editor);
    assert!(changed.is_empty(), "\n{}", changed.join("\n"));
}
