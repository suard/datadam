//! The button at the right edge of a column header, with an icon that shows how
//! the column is sorted.

mod window;

use std::time::Duration;

use datadam::app::{Action, Message, TabKind};
use datadam::worker::Response;
use datadam_core::domain::{Cell, ColumnMeta, ConnectionConfig, Dialect, DriverKind, ResultSet};
use datadam_core::testing::script;
use iced::{Color, Point, Rectangle, Size, Theme, Vector};
use window::{Window, app_with};

const LONG: &str = "a_very_long_column_name_that_does_not_fit_in_the_widest_column_of_the_grid";
/// What a cell keeps free at its left and right.
const PADDING: Vector = Vector::new(6.0, 3.0);
const BUTTON: Size = Size::new(24.0, 24.0);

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
        result: Ok(vec![result].into()),
        lost_session: false,
        in_transaction: Some(false),
        session_database: None,
    }));
    (Window::new(app, (1200.0, 700.0)), tab)
}

/// Where the button of the column before `next` belongs.
fn icon_before(window: &mut Window, next: &str) -> Rectangle {
    let next = window.visible(next).expect("the next header");
    let corner = next.position() - PADDING;
    Rectangle::new(Point::new(corner.x - BUTTON.width, corner.y), BUTTON)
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
        let count = |half: &[[u8; 3]]| half.iter().filter(|p| **p == accent).count();
        assert!(count(&down) > count(&up), "ascending: wide below");

        window.update(Message::SortColumn(tab, 0)).await;
        let [up, down] = halves(&mut window, &theme, icon);
        assert!(count(&up) > count(&down), "descending: wide above");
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
    let accent = rgb(theme.palette().primary);
    let count = |half: &[[u8; 3]]| half.iter().filter(|p| **p == accent).count();
    assert!(
        count(&arrow[1]) > count(&arrow[0]),
        "the arrow is there at once"
    );

    let after = |ms| Message::Frame(begun + Duration::from_millis(ms));
    let _ = window.app.update(after(149));
    assert_eq!(halves(&mut window, &theme, icon), arrow);
    let _ = window.app.update(after(150));
    let spinner = halves(&mut window, &theme, icon);
    assert!(spinner.iter().all(|half| !half.is_empty()), "a spinner");
    assert_ne!(spinner, arrow);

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
    // Once: the header around the button sorts too.
    assert_eq!(sorted(&window, tab), Some((0, false)));
    let name = window.visible("first").expect("the name");
    window.click_at(name.center());
    assert_eq!(sorted(&window, tab), Some((0, true)));
}

#[test]
fn the_icon_is_in_the_middle_of_its_button() {
    let (mut window, tab) = window();
    let button = icon_before(&mut window, LONG);
    for sorted in ["not", "ascending", "descending"] {
        let pixels = window.pixels(&Theme::Light, 2.0).part(button);
        let side = (BUTTON.width * 2.0) as usize;
        let drawn = |x: usize, y: usize| pixels[y * side + x] != pixels[0];
        let free = |empty: &dyn Fn(usize) -> bool| (0..side).take_while(|i| empty(*i)).count();
        let column = |x: usize| !(0..side).any(|y| drawn(x, y));
        let row = |y: usize| !(0..side).any(|x| drawn(x, y));
        let (left, right) = (free(&column), free(&|i| column(side - 1 - i)));
        let (top, bottom) = (free(&row), free(&|i| row(side - 1 - i)));
        assert!(left < side, "{sorted}: there is an icon");
        // The header is not at a whole pixel.
        let near = |a: usize, b: usize| a.abs_diff(b) <= 1;
        assert!(
            near(left, right) && near(top, bottom),
            "{sorted}: {left} {right} {top} {bottom}"
        );
        let _ = window.app.update(Message::SortColumn(tab, 0));
    }
}

#[test]
fn the_whole_button_lights_up_under_the_mouse() {
    for theme in [Theme::Light, Theme::Dark] {
        let (mut window, _) = window();
        let button = icon_before(&mut window, LONG);
        let header = Point::new(button.x - 2.0, button.y + 1.0);
        // Not the lowest pixels: the shadow of the tooltip is on those.
        let corners = [
            Point::new(button.x + 1.0, button.y + 1.0),
            Point::new(button.x + 22.0, button.y + 1.0),
            Point::new(button.x + 1.0, button.y + 17.0),
        ];
        let mut colors = |at: Point| {
            window.move_to(at);
            window.redraw();
            let pixels = window.pixels(&theme, 1.0);
            let [a, b, c] = corners.map(|p| pixels.at(p.x as usize, p.y as usize));
            assert!(a == b && b == c, "all of it has one colour");
            (a, pixels.at(header.x as usize, header.y as usize))
        };
        let (idle, around) = colors(Point::new(button.x - 30.0, button.center_y()));
        assert_eq!(idle, around, "the mouse is on the name");
        let (lit, around_lit) = colors(button.center());
        assert_ne!(lit, idle);
        assert_eq!(around_lit, around, "only the button");
    }
}

fn rgb(color: Color) -> [u8; 3] {
    let [r, g, b, _] = color.into_rgba8();
    [r, g, b]
}
