//! The icon at the right edge of a column header that shows how it is sorted.

mod window;

use std::time::Duration;

use datadam::app::{Action, Message, TabKind};
use datadam::worker::Response;
use datadam_core::domain::{Cell, ColumnMeta, ConnectionConfig, Dialect, DriverKind, ResultSet};
use datadam_core::testing::script;
use iced::{Color, Point, Rectangle, Size, Theme};
use window::{Window, app_with};

const LONG: &str = "a_very_long_column_name_that_does_not_fit_in_the_widest_column_of_the_grid";
/// What a cell keeps free at its left and right.
const PADDING: f32 = 6.0;
const ICON: Size = Size::new(10.0, 18.0);

fn window() -> (Window, u64) {
    let mut app = app_with(datadam_core::testing::ports());
    app.motion.enabled = false;
    let mut c = ConnectionConfig::new(DriverKind::MySql);
    c.password = "secret".into();
    let conn = c.id;
    app.config.upsert(c);
    let _ = app.update(Message::Do(Action::OpenSql {
        conn,
        database: None,
        sql: "SELECT 1".into(),
    }));
    let tab = app.active_tab.unwrap();
    let column = |name: &str| ColumnMeta {
        name: name.into(),
        type_name: "int".into(),
        origin: None,
    };
    let result = ResultSet {
        columns: ["first", LONG, "last"].map(column).into(),
        rows: vec![vec![Cell::Text("1".into()); 3]; 3].into(),
        ..ResultSet::default()
    };
    let _ = app.update(Message::Worker(Response::QueryDone {
        tab,
        sql: script(Dialect::MySql, "SELECT 1"),
        result: Ok(vec![result]),
        lost_session: false,
        in_transaction: Some(false),
        session_database: None,
        goes_on: true,
    }));
    (Window::new(app, (1200.0, 700.0)), tab)
}

/// Where the icon of the column before `next` belongs.
fn icon_before(window: &mut Window, next: &str) -> Rectangle {
    let next = window.visible(next).expect("the next header");
    let right = next.x - 2.0 * PADDING;
    Rectangle::new(Point::new(right - ICON.width, next.y), ICON)
}

/// The colours other than the background in the upper and the lower half.
fn halves(window: &mut Window, theme: &Theme, icon: Rectangle) -> [Vec<[u8; 3]>; 2] {
    let pixels = window.pixels(theme, 2.0);
    [0.0, icon.height / 2.0].map(|down| {
        let half = Rectangle {
            y: icon.y + down,
            height: icon.height / 2.0,
            ..icon
        };
        let mut part = pixels.part(half);
        let background = pixels.at((icon.x * 2.0) as usize, (icon.y * 2.0) as usize);
        part.retain(|p| *p != background);
        part
    })
}

fn sorted(window: &Window, tab: u64) -> Option<(usize, bool)> {
    match &window.app.tab(tab).unwrap().kind {
        TabKind::Sql(s) => s.query.sort.map(|s| (s.column, s.descending)),
        _ => panic!("a SQL tab"),
    }
}

#[tokio::test]
async fn the_icon_shows_how_a_column_is_sorted() {
    for theme in [Theme::Light, Theme::Dark] {
        let (mut window, tab) = window();
        let icon = icon_before(&mut window, LONG);
        let accent = rgb(theme.palette().primary);

        let [up, down] = halves(&mut window, &theme, icon);
        assert!(!up.is_empty() && !down.is_empty(), "both: not sorted");
        assert!(!up.contains(&accent) && !down.contains(&accent), "muted");

        window.update(Message::SortColumn(tab, 0)).await;
        let [up, down] = halves(&mut window, &theme, icon);
        assert!(up.contains(&accent) && down.is_empty(), "ascending");

        window.update(Message::SortColumn(tab, 0)).await;
        let [up, down] = halves(&mut window, &theme, icon);
        assert!(up.is_empty() && down.contains(&accent), "descending");
    }
}

#[tokio::test]
async fn a_sort_that_takes_long_shows_that_it_is_busy() {
    let (mut window, tab) = window();
    let theme = Theme::Light;
    let icon = icon_before(&mut window, LONG);
    let sort = window.app.update(Message::SortColumn(tab, 0));
    let begun = window.app.motion.now;
    let arrow = halves(&mut window, &theme, icon);
    assert!(arrow[1].is_empty(), "the arrow is there at once");

    let after = |ms| Message::Frame(begun + Duration::from_millis(ms));
    let _ = window.app.update(after(149));
    assert_eq!(halves(&mut window, &theme, icon), arrow);
    let _ = window.app.update(after(150));
    let [up, down] = halves(&mut window, &theme, icon);
    assert!(!up.is_empty() && !down.is_empty(), "a spinner");

    window.finish(sort).await;
    assert_eq!(halves(&mut window, &theme, icon), arrow);
}

#[test]
fn a_long_name_leaves_the_icon_in_view() {
    let (mut window, _) = window();
    let short = icon_before(&mut window, LONG);
    let long = icon_before(&mut window, "last");
    let [short, long] = [short, long].map(|icon| halves(&mut window, &Theme::Light, icon));
    assert!(!short[0].is_empty());
    assert_eq!(short, long, "the name does not run through the icon");
}

#[test]
fn a_click_on_the_icon_sorts() {
    let (mut window, tab) = window();
    let icon = icon_before(&mut window, LONG);
    window.click_at(icon.center());
    assert_eq!(sorted(&window, tab), Some((0, false)));
}

fn rgb(color: Color) -> [u8; 3] {
    let [r, g, b, _] = color.into_rgba8();
    [r, g, b]
}
