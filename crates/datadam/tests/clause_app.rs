//! The WHERE and ORDER BY fields of the data viewer.

mod window;

use std::sync::Arc;

use datadam::app::{Action, ActivePane, Clause, ClauseEdit, DataTab, Message, TabKind};
use datadam::ui::clause_input::clause_id;
use datadam::worker::Response;
use datadam_core::domain::{
    Cell, ColumnMeta, ConnectionConfig, Dialect, DriverKind, ResultSet, RowKey, Schema, ServerInfo,
    TableColumn, TableInfo, TableKind,
};
use datadam_core::testing::script;
use iced::keyboard::key::Named;
use iced::keyboard::{self, Key, Modifiers, key};
use iced::widget::text_editor::{Action as Edits, Edit};
use iced::{Event, Point, Rectangle, Theme, mouse};
use iced_test::selector::Candidate;
use window::{Window, answers, app_with, wait_for};

const LONG: &str = "aaaa = 1 AND bbbb = 2 AND cccc = 3 AND dddd = 4 AND eeee = 5 AND ffff = 6 AND \
                    gggg = 7 AND hhhh = 8 AND iiii = 9 AND jjjj = 10 AND kkkk = 11 AND llll = 12";

fn window() -> Window {
    window_on(DriverKind::MySql)
}

fn window_on(driver: DriverKind) -> Window {
    let mut app = app_with(datadam_core::testing::ports());
    app.motion.enabled = false;
    let mut c = ConnectionConfig::new(driver);
    c.password = "secret".into();
    let conn = c.id;
    app.config.upsert(c);
    let _ = app.update(Message::Worker(Response::Connected(
        conn,
        Ok(ServerInfo {
            version: "8".into(),
            flavor: driver,
        }),
    )));
    let _ = app.update(Message::Do(Action::OpenData {
        conn,
        database: "shop".into(),
        table: "orders".into(),
    }));
    let mut window = Window::new(app, (1300.0, 700.0));
    load(&mut window);
    window
}

const QUERY: &str = "SELECT * FROM `shop`.`orders` LIMIT 200";

fn load(window: &mut Window) {
    let tab = window.app.active_tab.unwrap();
    let _ = window.app.update(Message::Worker(Response::QueryDone {
        tab,
        sql: script(Dialect::MySql, QUERY),
        result: Ok(vec![ResultSet {
            columns: vec![ColumnMeta {
                name: "id".into(),
                type_name: "INT".into(),
                origin: None,
            }],
            rows: vec![vec![Cell::Text("7".into())]; 3].into(),
            ..ResultSet::default()
        }]
        .into()),
        lost_session: false,
        in_transaction: None,
        session_database: None,
    }));
}

fn data(window: &Window) -> &DataTab {
    match &window.app.tab(window.app.active_tab.unwrap()).unwrap().kind {
        TabKind::Data(d) => d,
        _ => panic!("not a data tab"),
    }
}

fn filter(window: &Window) -> String {
    data(window).filter.text().to_string()
}

fn caret(window: &Window) -> usize {
    data(window).filter.content().cursor().position.column
}

/// The editor behind a keyword: as it is laid out, wider than the field.
fn editor(window: &mut Window, clause: Clause) -> Rectangle {
    let id = clause_id(window.app.active_tab.unwrap(), clause);
    window
        .select(move |c: Candidate<'_>| match c {
            Candidate::Focusable {
                id: found, bounds, ..
            } if found == Some(&id) => Some(bounds),
            _ => None,
        })
        .first()
        .copied()
        .expect("the field")
}

fn write(window: &mut Window, text: &str) {
    window.send(iced_test::simulator::typewrite(text).collect());
}

fn paste(window: &mut Window, clause: Clause, text: &str) {
    let tab = window.app.active_tab.unwrap();
    let _ = window.app.update(Message::Clause {
        tab,
        clause,
        edit: ClauseEdit::Do(Edits::Edit(Edit::Paste(Arc::new(text.into())))),
    });
}

fn command(window: &mut Window, letter: &str, code: key::Code, more: Modifiers) {
    let key = Key::Character(letter.into());
    window.send(vec![Event::Keyboard(keyboard::Event::KeyPressed {
        key: key.clone(),
        modified_key: key,
        physical_key: key::Physical::Code(code),
        location: keyboard::Location::Standard,
        modifiers: Modifiers::COMMAND | more,
        text: None,
        repeat: false,
    })]);
}

/// Such as a foreign key to it, on the server that keeps a break as it is.
#[test]
fn a_key_with_a_line_break_is_in_view_and_can_be_added_to() {
    for driver in [DriverKind::MySql, DriverKind::Postgres] {
        let key = RowKey(vec![("code".into(), "one\r\ntwo\nx".into())]);
        let filter = driver.dialect().key_filter(&key);
        let mut window = window_on(driver);
        paste(&mut window, Clause::Where, &filter);
        assert_eq!(data(&window).filter.content().line_count(), 1);
        assert!(filter.contains(r"one\r\ntwo\nx"), "{filter}");
        window.click("WHERE");
        window.key(Named::End);
        write(&mut window, " AND x");
        assert_eq!(data(&window).filter.text(), format!("{filter} AND x"));
    }
}

/// The right end of the field: the left side of what is next to it.
fn field_end(window: &mut Window, clause: Clause) -> f32 {
    let next = match clause {
        Clause::Where => "ORDER BY",
        Clause::OrderBy => "Limit",
    };
    window.visible(next).unwrap().x - 14.0
}

#[test]
fn typing_goes_behind_the_keyword_that_cannot_be_erased() {
    let mut window = window();
    window.click("WHERE");
    write(&mut window, "id");
    assert_eq!(filter(&window), "id");
    for _ in 0..5 {
        window.key(Named::Backspace);
    }
    assert_eq!(filter(&window), "");
    assert!(window.shows("WHERE"));
    write(&mut window, "x");
    assert_eq!(filter(&window), "x");
    assert_eq!(data(&window).order_by.text(), "");
}

#[test]
fn enter_loads_the_rows_with_both() {
    let mut window = window();
    window.click("WHERE");
    write(&mut window, "id > 1");
    window.click("ORDER BY");
    write(&mut window, "id DESC");
    assert!(!data(&window).query.running);
    window.key(Named::Enter);
    assert!(data(&window).query.running);
    assert_eq!(filter(&window), "id > 1");
    assert_eq!(data(&window).order_by.text(), "id DESC");
}

#[test]
fn a_click_elsewhere_takes_the_focus_away() {
    let mut window = window();
    window.click("WHERE");
    write(&mut window, "a");
    // Right of the field, where the editor in it goes on out of sight.
    window.click("Limit");
    write(&mut window, "b");
    assert_eq!(filter(&window), "a");
}

#[test]
fn undo_and_redo() {
    let mut window = window();
    window.click("WHERE");
    write(&mut window, "one two");
    command(&mut window, "z", key::Code::KeyZ, Modifiers::empty());
    assert_eq!(filter(&window), "one ");
    command(&mut window, "z", key::Code::KeyZ, Modifiers::SHIFT);
    assert_eq!(filter(&window), "one two");
}

#[test]
fn the_keyword_and_the_text_get_their_colours() {
    let mut window = window();
    let colours = |window: &mut Window, theme: &Theme, part: Rectangle| {
        let mut found = window.pixels(theme, 1.0).part(part);
        found.sort();
        found.dedup();
        found
    };
    let blue = [0x56, 0x9c, 0xd6];
    let theme = Theme::Dark;
    let keyword = window.visible("WHERE").unwrap();
    assert!(!colours(&mut window, &theme, keyword).contains(&blue));
    paste(&mut window, Clause::Where, "HHHH LIKE 'HHHH' AND 1111");
    let text = Rectangle {
        width: 250.0,
        ..editor(&mut window, Clause::Where)
    };
    let near = |found: &[[u8; 3]], wanted: [u8; 3]| {
        found
            .iter()
            .any(|c| c.iter().zip(wanted).all(|(a, b)| a.abs_diff(b) < 12))
    };
    assert!(near(&colours(&mut window, &theme, keyword), blue));
    let found = colours(&mut window, &theme, text);
    assert!(near(&found, blue), "LIKE");
    assert!(near(&found, [0xce, 0x91, 0x78]), "the string");
    // The other field is still empty.
    let other = window.visible("ORDER BY").unwrap();
    assert!(!near(&colours(&mut window, &theme, other), blue));
}

#[test]
fn a_long_filter_scrolls_with_the_caret() {
    let mut window = window();
    window.click("WHERE");
    let start = editor(&mut window, Clause::Where).x;
    let end = field_end(&mut window, Clause::Where);
    paste(&mut window, Clause::Where, LONG);
    let char_width = datadam::ui::text_width::text_width("a", 14.0, datadam::ui::style::MONO);
    let caret_x =
        |window: &mut Window| editor(window, Clause::Where).x + caret(window) as f32 * char_width;
    let at_end = caret_x(&mut window);
    assert!(at_end > end - 10.0 && at_end < end, "{at_end} {end}");

    // A click lands on the character that is there.
    let y = editor(&mut window, Clause::Where).center_y();
    window.click_at(Point::new(start + 10.5 * char_width, y));
    let clicked = caret_x(&mut window);
    assert!((clicked - start - 10.5 * char_width).abs() < char_width);
    write(&mut window, "#");
    assert!(filter(&window).find('#').unwrap() > 50);

    window.key(Named::Home);
    assert_eq!(caret(&window), 0);
    assert_eq!(editor(&mut window, Clause::Where).x, start);
}

/// iced's editor gets its caret wrong once it scrolls by itself.
#[test]
fn a_long_paste_is_drawn_where_the_caret_is() {
    let mut window = window();
    window.click("WHERE");
    paste(&mut window, Clause::Where, &format!("{LONG} HHHH"));
    let end = field_end(&mut window, Clause::Where);
    let line = editor(&mut window, Clause::Where);
    let last = Rectangle {
        x: end - 26.0,
        width: 16.0,
        ..line
    };
    let mut found = window.pixels(&Theme::Dark, 1.0).part(last);
    found.sort();
    found.dedup();
    assert!(found.len() > 3, "the last letters are not there");
}

#[test]
fn dragging_past_the_end_selects_to_there() {
    let mut window = window();
    paste(&mut window, Clause::Where, "id > 100");
    let line = editor(&mut window, Clause::Where);
    window.move_to(Point::new(line.x + 1.0, line.center_y()));
    let button = mouse::Button::Left;
    window.send(vec![Event::Mouse(mouse::Event::ButtonPressed(button))]);
    window.move_to(Point::new(1200.0, line.center_y() + 200.0));
    window.send(vec![Event::Mouse(mouse::Event::ButtonReleased(button))]);
    let selection = data(&window).filter.content().selection();
    assert_eq!(selection.as_deref(), Some("id > 100"));
    window.move_to(Point::new(line.x + 20.0, line.center_y()));
    let selection = data(&window).filter.content().selection();
    assert_eq!(selection.as_deref(), Some("id > 100"));
}

#[test]
fn a_paste_of_more_lines_becomes_one_or_is_refused() {
    let mut window = window();
    let toasts = window.app.toasts.len();
    paste(&mut window, Clause::Where, "a = 1\n  AND b = 2\n");
    assert_eq!(filter(&window), "a = 1 AND b = 2");
    assert_eq!(window.app.toasts.len(), toasts);
    paste(&mut window, Clause::Where, " -- c\nAND d = 3");
    assert_eq!(filter(&window), "a = 1 AND b = 2");
    assert_eq!(window.app.toasts.len(), toasts + 1);
}

/// Many lines: more than the window reads itself.
fn long_lines(first: &str) -> String {
    let mut lines = vec![first];
    lines.resize(20_000, "OR a = 1");
    lines.join("\n")
}

fn pasted(window: &Window, clause: Clause, text: &str) -> Message {
    Message::Clause {
        tab: window.app.active_tab.unwrap(),
        clause,
        edit: ClauseEdit::Do(Edits::Edit(Edit::Paste(Arc::new(text.into())))),
    }
}

#[tokio::test]
async fn a_long_paste_is_read_by_the_worker() {
    let mut window = window();
    let tab = window.app.active_tab.unwrap();
    paste(&mut window, Clause::Where, "b = 2 ");
    let long = long_lines("OR c = 3");
    let read = window.app.update(pasted(&window, Clause::Where, &long));
    assert_eq!(filter(&window), "b = 2 ", "nobody read it yet");
    // What it goes behind stays as it is, and is not what the user wants to run.
    let edit = |edit| Message::Clause {
        tab,
        clause: Clause::Where,
        edit,
    };
    for message in [
        edit(ClauseEdit::Do(Edits::Edit(Edit::Insert('x')))),
        edit(ClauseEdit::Do(Edits::SelectAll)),
        edit(ClauseEdit::Undo),
        // This one is for later.
        Message::Do(Action::ReloadData(tab)),
    ] {
        let _ = window.app.update(message);
        assert_eq!(filter(&window), "b = 2 ");
        assert!(!data(&window).query.running);
    }

    for line in answers(read) {
        let _ = window.app.update(line);
    }
    let whole = format!("b = 2 {}", long.replace('\n', " "));
    assert!(filter(&window) == whole);
    assert_eq!(caret(&window), whole.len());
    assert!(data(&window).query.running);
    assert!(data(&window).unapplied() == Default::default());
    load(&mut window);
    assert!(!data(&window).query.running, "once");
    let _ = window.app.update(edit(ClauseEdit::Undo));
    assert_eq!(filter(&window), "b = 2 ", "one step");
    let _ = window.app.update(Message::Do(Action::ReloadData(tab)));
    assert!(data(&window).query.running);
}

#[tokio::test]
async fn a_long_paste_that_means_something_else_is_refused() {
    let mut window = window();
    let toasts = window.app.toasts.len();
    let text = long_lines("a = 'two\nlines'");
    let read = window.app.update(pasted(&window, Clause::Where, &text));
    assert_eq!(window.app.toasts.len(), toasts);
    window.finish(read).await;
    assert_eq!(filter(&window), "");
    assert_eq!(window.app.toasts.len(), toasts + 1);
    assert_eq!(window.app.toasts[toasts].title, "Nothing was pasted");
    paste(&mut window, Clause::Where, "a = 1");
    assert_eq!(filter(&window), "a = 1", "the field works again");
}

/// Another text in the field, or another paste, is newer.
#[tokio::test]
async fn a_long_paste_does_not_replace_what_the_app_put_there() {
    let mut window = window();
    let tab = window.app.active_tab.unwrap();
    let late = window
        .app
        .update(pasted(&window, Clause::OrderBy, &long_lines("a")));
    let _ = window.app.update(Message::SortColumn(tab, 0));
    assert_eq!(data(&window).order_by.text(), "`id` ASC");
    let newer = pasted(&window, Clause::OrderBy, &long_lines(", b"));
    let newer = window.app.update(newer);
    window.finish(late).await;
    assert_eq!(data(&window).order_by.text(), "`id` ASC");
    window.finish(newer).await;
    assert!(data(&window).order_by.text().starts_with("`id` ASC, b OR"));
}

/// `#` is an operator in PostgreSQL and starts a comment in MySQL.
#[test]
fn the_dialect_decides_what_a_comment_is() {
    for (driver, pasted) in [(DriverKind::MySql, ""), (DriverKind::Postgres, "a # 1 = 2")] {
        let mut window = window_on(driver);
        paste(&mut window, Clause::Where, "a # 1\n= 2");
        assert_eq!(filter(&window), pasted);
    }
}

#[test]
fn a_header_click_fills_order_by_and_only_a_change_clears_its_arrow() {
    let mut window = window();
    let tab = window.app.active_tab.unwrap();
    let _ = window.app.update(Message::SortColumn(tab, 0));
    load(&mut window);
    assert_eq!(data(&window).order_by.text(), "`id` ASC");
    window.click("ORDER BY");
    window.key(Named::End);
    assert!(data(&window).sort.is_some());
    write(&mut window, " ");
    assert!(data(&window).sort.is_none());
}

/// The app gets the key because no field used it.
fn tab(window: &mut Window, shift: bool) {
    window.key(Named::Tab);
    wait_for(window.update(Message::NavKey {
        key: Named::Tab,
        shift,
    }));
}

#[test]
fn tab_goes_through_the_fields_and_then_to_the_rows() {
    let mut window = window();
    window.click("WHERE");
    write(&mut window, "1");
    tab(&mut window, false);
    write(&mut window, "2");
    tab(&mut window, false);
    write(&mut window, "5");
    let limit = |window: &Window| data(window).limit.clone();
    assert_eq!(filter(&window), "1");
    assert_eq!(data(&window).order_by.text(), "2");
    assert_eq!(limit(&window), "2005");

    tab(&mut window, false);
    assert_eq!(window.app.active_pane(), ActivePane::Grid);
    write(&mut window, "9");
    assert_eq!(limit(&window), "2005", "no field has the focus");
    tab(&mut window, false);
    assert_eq!(window.app.active_pane(), ActivePane::Navigator);
}

#[test]
fn shift_tab_goes_back_through_the_fields() {
    let mut window = window();
    window.click("ORDER BY");
    tab(&mut window, true);
    write(&mut window, "1");
    assert_eq!(filter(&window), "1");
    assert_eq!(data(&window).order_by.text(), "");
    tab(&mut window, true);
    assert_eq!(window.app.active_pane(), ActivePane::Navigator);
    write(&mut window, "2");
    assert_eq!(filter(&window), "1");
}

#[test]
fn up_and_down_are_left_to_the_app() {
    let mut window = window();
    window.click("WHERE");
    write(&mut window, "12");
    let sent = window.sent.len();
    window.key(Named::ArrowUp);
    window.key(Named::ArrowDown);
    window.key(Named::Tab);
    assert_eq!(window.sent.len(), sent);
    assert_eq!(caret(&window), 2);
}

/// The names in the database arrive.
fn names(window: &mut Window) {
    let conn = window.app.tab(window.app.active_tab.unwrap()).unwrap().conn;
    let round = window.app.conns[&conn].round;
    let table = |name: &str| TableInfo {
        name: name.into(),
        kind: TableKind::Table,
        engine: None,
        rows_estimate: None,
        comment: String::new(),
    };
    let column = |table: &str, name: &str| TableColumn {
        table: table.into(),
        name: name.into(),
        column_type: "int".into(),
        nullable: false,
        primary: name == "id",
        comment: String::new(),
    };
    let schema = Schema::new(
        vec![table("orders"), table("customers")],
        vec![
            column("orders", "id"),
            column("orders", "status"),
            column("orders", "state"),
            column("orders", "order"),
            column("customers", "street"),
        ],
        Vec::new(),
    );
    let _ = window.app.update(Message::Worker(Response::SchemaLoaded {
        conn,
        round,
        database: "shop".into(),
        result: Ok(Arc::new(schema)),
    }));
}

fn suggested(window: &Window) -> Vec<String> {
    let list = window.app.completion.as_ref();
    let items = list.map_or(&[][..], |c| &c.found.items);
    items.iter().map(|s| s.label.clone()).collect()
}

#[test]
fn the_names_load_once_someone_uses_a_field() {
    let mut window = window();
    let conn = window.app.tab(window.app.active_tab.unwrap()).unwrap().conn;
    assert!(!window.app.conns[&conn].schemas.is_loading("shop"));
    window.click("WHERE");
    assert!(window.app.conns[&conn].schemas.is_loading("shop"));
    write(&mut window, "st");
    assert!(window.app.completion.as_ref().unwrap().loading);
    names(&mut window);
    assert!(suggested(&window).contains(&"status".to_string()));
}

#[test]
fn enter_inserts_a_suggestion_and_then_loads_the_rows() {
    let mut window = window();
    window.click("WHERE");
    names(&mut window);
    write(&mut window, "id = 1 AND stat");
    let found = suggested(&window);
    assert!(found.contains(&"status".to_string()), "{found:?}");
    assert!(!found.contains(&"street".to_string()), "of another table");
    // One frame for where the caret is.
    window.pixels(&iced::Theme::Dark, 1.0);
    assert!(window.visible("run").is_some() && window.visible("new line").is_none());
    // Enter only takes a line that was chosen.
    loop {
        window.key(Named::ArrowDown);
        let list = window.app.completion.as_ref().expect("the list");
        if list.found.items[list.chosen].label == "status" {
            break;
        }
    }
    window.key(Named::Enter);
    assert_eq!(filter(&window), "id = 1 AND status");
    assert!(!data(&window).query.running);
    write(&mut window, " = 2");
    assert_eq!(filter(&window), "id = 1 AND status = 2");
    window.key(Named::Enter);
    assert!(data(&window).query.running);

    load(&mut window);
    // Three words, and then the suggestion as a whole.
    for _ in 0..4 {
        command(&mut window, "z", key::Code::KeyZ, Modifiers::empty());
    }
    assert_eq!(filter(&window), "id = 1 AND stat");
}

#[test]
fn order_by_has_its_own_list_and_the_quotes_of_the_dialect() {
    for (driver, quoted) in [
        (DriverKind::MySql, "`order`"),
        (DriverKind::Postgres, "\"order\""),
    ] {
        let mut window = window_on(driver);
        let tab = window.app.active_tab.unwrap();
        let _ = window.app.update(Message::SortColumn(tab, 0));
        load(&mut window);
        window.click("ORDER BY");
        names(&mut window);
        command(&mut window, "a", key::Code::KeyA, Modifiers::empty());
        write(&mut window, "orde");
        window.key(Named::Tab);
        assert_eq!(data(&window).order_by.text(), quoted);
        assert!(data(&window).sort.is_none());
        assert_eq!(filter(&window), "");
    }
}

#[test]
fn the_list_goes_with_escape_and_with_the_focus() {
    let mut window = window();
    window.click("WHERE");
    names(&mut window);
    write(&mut window, "st");
    assert!(!suggested(&window).is_empty());
    window.key(Named::Escape);
    let _ = window.app.update(Message::Escape);
    assert!(window.app.completion.is_none());
    write(&mut window, "a");
    assert_eq!(filter(&window), "sta", "still has the focus");
    write(&mut window, " = st");
    assert!(!suggested(&window).is_empty());
    tab_away(&mut window);
    assert!(window.app.completion.is_none());
    write(&mut window, "st");
    let list = window.app.completion.as_ref().expect("a list");
    assert_eq!(list.at.clause, Some(Clause::OrderBy));
    window.click("WHERE");
    assert!(window.app.completion.is_none());
}

/// Shift+Tab is never for the list; from `WHERE` this goes on.
fn tab_away(window: &mut Window) {
    wait_for(window.update(Message::NavKey {
        key: Named::Tab,
        shift: false,
    }));
}

#[test]
fn the_list_is_under_the_caret_and_a_click_inserts() {
    let mut window = window();
    window.click("WHERE");
    names(&mut window);
    paste(&mut window, Clause::Where, LONG);
    write(&mut window, " AND statu");
    // One frame for where the caret is.
    window.pixels(&Theme::Dark, 1.0);
    let field = editor(&mut window, Clause::Where);
    window.picture("clause");
    let end = field_end(&mut window, Clause::Where);
    let y = field.y + field.height + 4.0 + 1.0 + 4.0 + 13.0;
    window.click_at(Point::new(end - 20.0, y));
    assert_eq!(filter(&window), format!("{LONG} AND status"));
    write(&mut window, "!");
    assert!(filter(&window).ends_with("status!"), "still has the focus");
}

#[test]
fn the_query_is_in_the_log_and_not_above_the_rows() {
    let window = window();
    assert!(!window.shows(QUERY));
    let line = window.app.log.last().unwrap();
    assert!(line.contains(&format!("{QUERY} · 3 row(s) in ")), "{line}");
    assert!(window.shows(line));
}
