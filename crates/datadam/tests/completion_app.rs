//! Suggestions in the SQL editor, with the keys, the mouse and the real view.

mod window;

use std::sync::Arc;

use datadam::app::{Action, CompletionMessage, DbChoice, Menu, Message, TabKind};
use datadam::worker::{Response, SessionDatabase};
use datadam_core::domain::{
    ConnId, ConnectionConfig, Dialect, DriverKind, ForeignKey, ResultSet, Schema, ServerInfo,
    TableColumn, TableInfo, TableKind,
};
use datadam_core::testing::{readings, script};
use iced::keyboard::{self, Key, Location, Modifiers, key};
use iced::widget::text_editor;
use iced::{Event, Point, Theme, mouse};
use iced_test::simulator::typewrite;
use window::{Window, app_with};

struct Desk {
    window: Window,
    conn: ConnId,
    tab: u64,
}

fn schema() -> Schema {
    let column = |table: &str, name: &str, kind: &str, comment: &str| TableColumn {
        table: table.into(),
        name: name.into(),
        column_type: kind.into(),
        nullable: !name.ends_with("id"),
        primary: name == "id",
        comment: comment.into(),
    };
    let table = |name: &str, kind, rows| TableInfo {
        name: name.into(),
        kind,
        engine: None,
        rows_estimate: rows,
        comment: String::new(),
    };
    Schema::new(
        vec![
            table("customers", TableKind::Table, Some(12_345)),
            table("current_orders", TableKind::View, None),
            table("orders", TableKind::Table, Some(98_765)),
        ],
        vec![
            column("customers", "id", "int", ""),
            column("customers", "name", "varchar(80)", ""),
            column("customers", "country_code", "char(2)", "ISO 3166"),
            column("orders", "id", "int", ""),
            column("orders", "customer_id", "int", "Who pays"),
            column("orders", "created_at", "datetime", ""),
            column("orders", "currency", "char(3)", ""),
            column("orders", "Total", "decimal(10,2)", ""),
        ],
        vec![ForeignKey {
            name: "fk_customer".into(),
            table: "orders".into(),
            columns: vec!["customer_id".into()],
            ref_database: "shop".into(),
            ref_table: "customers".into(),
            ref_columns: vec!["id".into()],
        }],
    )
}

impl Desk {
    /// A connected SQL tab with the caret at the end of this text, in the
    /// editor, before any names are there.
    fn without_names(driver: DriverKind, sql: &str) -> Self {
        let mut app = app_with(datadam_core::testing::ports());
        app.motion.enabled = false;
        let mut c = ConnectionConfig::new(driver);
        c.name = "Shop".into();
        c.password = "secret".into();
        let conn = c.id;
        app.config.upsert(c);
        let _ = app.update(Message::Do(Action::OpenSql {
            conn,
            database: Some("shop".into()),
            sql: sql.into(),
        }));
        let tab = app.active_tab.unwrap();
        let mut desk = Self {
            window: Window::new(app, (1100.0, 720.0)),
            conn,
            tab,
        };
        desk.answer(Response::Connected(
            conn,
            Ok(ServerInfo {
                version: "1".into(),
                flavor: driver,
            }),
        ));
        desk.answer(Response::Databases(
            conn,
            Ok(vec!["shop".into(), "stock".into()]),
        ));
        // Next to the text, so that the caret is at its end.
        desk.window.click_at(Point::new(900.0, 260.0));
        desk.editor(text_editor::Action::Move(text_editor::Motion::DocumentEnd));
        desk
    }

    fn of(driver: DriverKind, sql: &str) -> Self {
        let mut desk = Self::without_names(driver, sql);
        desk.names(Ok(schema()));
        desk
    }

    fn new(sql: &str) -> Self {
        Self::of(DriverKind::MariaDb, sql)
    }

    fn answer(&mut self, response: Response) {
        let _ = self.window.app.update(Message::Worker(response));
    }

    fn names(&mut self, result: Result<Schema, String>) {
        let round = self.window.app.conns[&self.conn].round;
        self.answer(Response::SchemaLoaded {
            conn: self.conn,
            round,
            database: "shop".into(),
            result: result.map(Arc::new),
        });
    }

    fn editor(&mut self, action: text_editor::Action) {
        let _ = self.window.app.update(Message::Editor(self.tab, action));
    }

    fn types(&mut self, text: &str) {
        self.window.send(typewrite(text).collect());
    }

    fn press(&mut self, key: key::Named) {
        self.press_with(key, Modifiers::empty());
    }

    fn press_with(&mut self, key: key::Named, modifiers: Modifiers) {
        let key = Key::Named(key);
        self.window
            .send(vec![Event::Keyboard(keyboard::Event::KeyPressed {
                key: key.clone(),
                modified_key: key,
                physical_key: key::Physical::Unidentified(key::NativeCode::Unidentified),
                location: Location::Standard,
                modifiers,
                text: None,
                repeat: false,
            })]);
    }

    /// The key, and what the app itself does with it.
    fn escape(&mut self) {
        self.press(key::Named::Escape);
        let _ = self.window.app.update(Message::Escape);
    }

    fn text(&self) -> String {
        match &self.window.app.tab(self.tab).unwrap().kind {
            TabKind::Sql(s) => s.editor.text(),
            _ => panic!("not a SQL tab"),
        }
    }

    fn is_open(&self) -> bool {
        self.window.app.completion.is_some()
    }

    fn labels(&self) -> Vec<&str> {
        let list = self.window.app.completion.as_ref();
        list.map_or_else(Vec::new, |c| {
            c.found.items.iter().map(|s| s.label.as_str()).collect()
        })
    }

    fn chosen(&self) -> &str {
        let list = self.window.app.completion.as_ref().expect("a list");
        &list.found.items[list.chosen].label
    }

    fn picture(&mut self, name: &str) {
        self.window.picture(name);
    }
}

#[test]
fn typing_opens_it_and_tab_inserts() {
    let mut desk = Desk::new("SELECT * FROM ");
    assert!(!desk.is_open());
    desk.types("cu");
    assert_eq!(desk.labels()[..2], ["customers", "current_orders"]);
    desk.press(key::Named::Tab);
    assert_eq!(desk.text(), "SELECT * FROM customers");
    assert!(!desk.is_open());
    // The next Tab is for the editor again.
    desk.press(key::Named::Tab);
    assert_eq!(desk.text(), "SELECT * FROM customers    ");
}

#[test]
fn postgres_gets_its_own_quotes() {
    let mut desk = Desk::of(DriverKind::Postgres, "SELECT * FROM orders WHERE ");
    desk.types("tot");
    desk.press(key::Named::Tab);
    assert_eq!(desk.text(), "SELECT * FROM orders WHERE \"Total\"");
    let mut desk = Desk::new("SELECT * FROM orders WHERE ");
    desk.types("tot");
    desk.press(key::Named::Tab);
    assert_eq!(desk.text(), "SELECT * FROM orders WHERE Total");
}

#[test]
fn postgres_without_a_schema_means_public() {
    let mut desk = Desk::without_names(DriverKind::Postgres, "SELECT * FROM ");
    let _ = desk
        .window
        .app
        .update(Message::SetDatabase(desk.tab, DbChoice(None)));
    let round = desk.window.app.conns[&desk.conn].round;
    desk.answer(Response::SchemaLoaded {
        conn: desk.conn,
        round,
        database: "public".into(),
        result: Ok(Arc::new(schema())),
    });
    desk.types("cust");
    assert_eq!(desk.chosen(), "customers");
}

#[test]
fn the_arrows_choose_and_go_round() {
    let mut desk = Desk::new("SELECT * FROM ");
    desk.types("cu");
    desk.press(key::Named::ArrowDown);
    assert_eq!(desk.chosen(), "current_orders");
    desk.press(key::Named::ArrowUp);
    desk.press(key::Named::ArrowUp);
    assert_eq!(desk.chosen(), *desk.labels().last().unwrap());
    desk.press(key::Named::ArrowDown);
    assert_eq!(desk.chosen(), "customers");
    desk.press(key::Named::PageDown);
    assert_eq!(desk.chosen(), *desk.labels().last().unwrap());
    desk.press(key::Named::PageUp);
    desk.press(key::Named::Enter);
    assert_eq!(desk.text(), "SELECT * FROM customers");
}

#[test]
fn the_chosen_line_stays_in_view() {
    let mut desk = Desk::new("SELECT * FROM orders WHERE ");
    desk.press_with(key::Named::Space, Modifiers::CTRL);
    assert!(desk.labels().len() > 20);
    for _ in 0..12 {
        desk.press(key::Named::ArrowDown);
    }
    let list = desk.window.app.completion.as_ref().unwrap();
    assert_eq!((list.chosen, list.top), (12, 5.0));
    // Back up it only scrolls when it has to.
    desk.press(key::Named::ArrowUp);
    assert_eq!(desk.window.app.completion.as_ref().unwrap().top, 5.0);
}

#[test]
fn enter_is_a_new_line_until_something_is_chosen() {
    // The list has one line, several of which the first is the finished word,
    // or a word that is not finished.
    for (before, typed, next) in [
        ("", "select id", "from klant"),
        ("", "SELECT * FROM klant ORDER BY id", "LIMIT 2"),
        ("SELECT * FROM orders ", "ORDER BY id", "LIMIT 2"),
        ("SELECT * FROM ", "cust", "WHERE"),
        ("SELECT * FROM orders o ", "JOIN ", "customers"),
    ] {
        let mut desk = Desk::new(before);
        desk.types(typed);
        assert!(desk.is_open(), "{typed}");
        desk.press(key::Named::Enter);
        assert!(!desk.is_open());
        assert_eq!(desk.text(), format!("{before}{typed}\n"));
        desk.types(next);
        assert_eq!(desk.text(), format!("{before}{typed}\n{next}"));
    }
}

#[test]
fn enter_inserts_what_was_chosen() {
    let mut desk = Desk::new("SELECT * FROM orders ORDER BY ");
    desk.types("id");
    assert!(desk.labels().len() > 1, "customer_id fits too");
    desk.press(key::Named::ArrowDown);
    let chosen = desk.chosen().to_string();
    desk.press(key::Named::Enter);
    let text = format!("SELECT * FROM orders ORDER BY {chosen}");
    assert_eq!(desk.text(), text);
    // And the next one is a new line.
    desk.press(key::Named::Enter);
    assert_eq!(desk.text(), text + "\n");

    // It stays chosen while the word goes on.
    let mut desk = Desk::new("SELECT * FROM ");
    desk.types("cu");
    desk.press(key::Named::ArrowDown);
    desk.types("rr");
    desk.press(key::Named::Enter);
    assert_eq!(desk.text(), "SELECT * FROM current_orders");
}

#[test]
fn enter_inserts_from_a_list_that_was_asked_for() {
    let mut desk = Desk::new("SELECT * FROM cust");
    desk.press_with(key::Named::Space, Modifiers::CTRL);
    desk.press(key::Named::Enter);
    assert_eq!(desk.text(), "SELECT * FROM customers");
    // That was for this word, and not for the next one.
    let mut desk = Desk::new("SELECT * FROM cust");
    desk.press_with(key::Named::Space, Modifiers::CTRL);
    desk.types(" wh");
    assert!(desk.is_open());
    desk.press(key::Named::Enter);
    assert_eq!(desk.text(), "SELECT * FROM cust wh\n");
    // Also when the list for the next one is there at once.
    let sql = "SELECT * FROM customers WHERE customers";
    let mut desk = Desk::new(sql);
    desk.press_with(key::Named::Space, Modifiers::CTRL);
    assert!(desk.is_open());
    desk.types(".");
    assert_eq!(desk.labels().first(), Some(&"id"));
    desk.press(key::Named::Enter);
    assert_eq!(desk.text(), format!("{sql}.\n"));
}

#[test]
fn the_list_shows_what_enter_does() {
    let mut desk = Desk::new("SELECT * FROM ");
    desk.types("cu");
    // From left to right, all in view.
    let has = |desk: &mut Desk, keys: &[&str]| {
        // One frame for where the caret is.
        desk.window.pixels(&Theme::Dark, 1.0);
        let places = keys.iter().map(|key| desk.window.visible(key).map(|p| p.x));
        let places: Option<Vec<f32>> = places.collect();
        places.is_some_and(|places| places.is_sorted())
    };
    let not_yet = ["Tab", "insert", "Arrows", "choose", "Enter", "new line"];
    let chosen = ["Enter or Tab", "insert"];
    assert!(has(&mut desk, &not_yet) && !has(&mut desk, &chosen));
    // The first line only looks chosen when it is.
    let filled = |desk: &mut Desk| {
        let tile = |desk: &mut Desk, letter| desk.window.visible(letter).expect("a line").center();
        let (first, second) = (tile(desk, "T"), tile(desk, "V"));
        let pixels = desk.window.pixels(&Theme::Dark, 1.0);
        let beside = |at: Point| pixels.at(at.x as usize + 220, at.y as usize + 7);
        beside(first) != beside(second)
    };
    assert!(!filled(&mut desk));
    desk.press(key::Named::ArrowDown);
    desk.press(key::Named::ArrowUp);
    assert_eq!(desk.chosen(), "customers");
    assert!(has(&mut desk, &chosen) && !has(&mut desk, &not_yet));
    assert!(filled(&mut desk));
}

#[test]
fn a_join_writes_itself() {
    let mut desk = Desk::new("SELECT * FROM orders o JOIN");
    desk.types(" ");
    desk.press(key::Named::Tab);
    desk.types(" c ON ");
    assert_eq!(desk.chosen(), "c.id = o.customer_id");
    desk.picture("join");
    desk.press(key::Named::Tab);
    assert_eq!(
        desk.text(),
        "SELECT * FROM orders o JOIN customers c ON c.id = o.customer_id"
    );
}

#[test]
fn a_function_leaves_the_caret_between_its_parentheses() {
    let mut desk = Desk::new("SELECT ");
    desk.types("coal");
    desk.press(key::Named::Tab);
    desk.types("x");
    assert_eq!(desk.text(), "SELECT COALESCE(x)");
}

#[test]
fn escape_closes_it_until_the_next_word() {
    let mut desk = Desk::new("SELECT * FROM orders WHERE ");
    desk.types("c");
    assert!(desk.is_open());
    desk.escape();
    assert!(!desk.is_open());
    desk.types("u");
    assert!(!desk.is_open(), "still the same word");
    assert!(desk.text().ends_with("cu"), "the editor kept its focus");
    desk.types(" = c");
    assert!(desk.is_open());
}

#[test]
fn it_can_be_asked_for() {
    let mut desk = Desk::new("SELECT * FROM orders WHERE ");
    desk.press_with(key::Named::Space, Modifiers::CTRL);
    assert_eq!(desk.chosen(), "id");
    desk.escape();
    desk.press_with(key::Named::Escape, Modifiers::ALT);
    assert_eq!(desk.chosen(), "id");
    assert_eq!(desk.text(), "SELECT * FROM orders WHERE ");
    // It stays while a word is typed and erased again.
    desk.types("cur");
    assert_eq!(desk.chosen(), "currency");
    for _ in 0..3 {
        desk.press(key::Named::Backspace);
    }
    assert_eq!(desk.chosen(), "id");
}

#[test]
fn a_letter_reads_the_text_once() {
    let mut desk = Desk::new("SELECT * FROM orders WHERE ");
    let mut reads = |what: &str, action: fn(&mut Desk)| {
        let before = readings();
        action(&mut desk);
        assert_eq!(readings() - before, 1, "{what}");
        desk.is_open()
    };
    assert!(reads("a letter", |d| d.types("c")));
    assert!(reads("asked for", |d| d
        .press_with(key::Named::Space, Modifiers::CTRL)));
    assert!(reads("the same word", |d| d.types("u")));
    assert!(!reads("the word after it", |d| d.types(" ")));
    assert!(reads("asked for", |d| d
        .press_with(key::Named::Space, Modifiers::CTRL)));
    assert!(!reads("nothing to suggest", |d| d.types("'")));
}

#[test]
fn it_was_asked_for_one_word_only() {
    // Without a table there are columns only when someone asks.
    let mut desk = Desk::new("SELECT ");
    desk.types("cu");
    assert!(!desk.labels().contains(&"currency"));
    desk.press_with(key::Named::Space, Modifiers::CTRL);
    assert!(desk.labels().contains(&"currency"));
    desk.types("r");
    assert_eq!(desk.chosen(), "currency", "the same word");
    desk.types(",");
    assert!(!desk.is_open(), "nobody asked for this one");
    desk.types("cu");
    assert!(!desk.labels().contains(&"currency"));
    // Also when the next word has a list of its own.
    let mut desk = Desk::new("SELECT * FROM orders o");
    desk.press_with(key::Named::Space, Modifiers::CTRL);
    assert!(desk.is_open());
    desk.types(" JOIN");
    desk.types(" ");
    assert_eq!(desk.chosen(), "customers");
    let list = desk.window.app.completion.as_ref().unwrap();
    assert!(
        list.found
            .items
            .iter()
            .any(|s| s.detail == "via customer_id")
    );
}

#[test]
fn asking_does_not_last_where_nothing_fits() {
    // A new name is made up after `AS`, and a string is no place for one.
    for (sql, typed) in [("SELECT id AS", " "), ("SELECT id", "'")] {
        let mut desk = Desk::new(sql);
        desk.press_with(key::Named::Space, Modifiers::CTRL);
        assert!(desk.is_open());
        desk.types(typed);
        assert!(!desk.is_open(), "{typed:?}");
        desk.types("cu");
        assert!(!desk.is_open(), "{typed:?}");
    }
}

#[test]
fn a_list_that_was_asked_for_and_closed_stays_closed() {
    let mut desk = Desk::new("SELECT ");
    desk.press_with(key::Named::Space, Modifiers::CTRL);
    desk.types("c");
    desk.escape();
    desk.types("u");
    assert!(!desk.is_open(), "still the same word");
    desk.types(",");
    assert!(!desk.is_open());
    desk.types("c");
    assert!(desk.is_open());
    assert!(!desk.labels().contains(&"currency"), "nobody asked");
}

#[test]
fn asking_in_one_tab_does_not_count_in_another() {
    let mut desk = Desk::new("SELECT ");
    let first = desk.tab;
    let _ = desk.window.app.update(Message::Do(Action::OpenSql {
        conn: desk.conn,
        database: Some("shop".into()),
        sql: "SELECT ".into(),
    }));
    desk.tab = desk.window.app.active_tab.unwrap();
    desk.editor(text_editor::Action::Move(text_editor::Motion::DocumentEnd));
    let ask = Message::Completion(desk.tab.into(), CompletionMessage::Ask);
    let _ = desk.window.app.update(ask);
    assert!(desk.labels().contains(&"currency"));
    // The first tab has a word at the same place.
    desk.window.app.active_tab = Some(first);
    desk.tab = first;
    desk.editor(text_editor::Action::Edit(text_editor::Edit::Insert('c')));
    let list = desk.window.app.completion.as_ref().expect("a list");
    assert_eq!(list.at.tab, first);
    assert!(!desk.labels().contains(&"currency"), "nobody asked here");
}

#[test]
fn it_goes_when_the_caret_does() {
    let open = || {
        let mut desk = Desk::new("SELECT * FROM orders WHERE ");
        desk.types("c");
        assert!(desk.is_open());
        desk
    };
    let mut desk = open();
    desk.press(key::Named::ArrowLeft);
    assert!(!desk.is_open());
    let mut desk = open();
    desk.window.click_at(Point::new(900.0, 260.0));
    assert!(!desk.is_open());
    let mut desk = open();
    let _ = desk.window.app.update(Message::ShowMenu(Menu::File));
    assert!(!desk.is_open());
    let mut desk = open();
    let action = Action::EditConnection(desk.conn);
    let _ = desk.window.app.update(Message::Do(action));
    assert!(!desk.is_open(), "a window on top");
    let mut desk = open();
    let action = Action::OpenSql {
        conn: desk.conn,
        database: None,
        sql: String::new(),
    };
    let _ = desk.window.app.update(Message::Do(action));
    assert!(!desk.is_open(), "another tab");
}

#[test]
fn it_does_not_open_for_what_is_pasted_or_in_a_string() {
    let mut desk = Desk::new("SELECT * FROM orders WHERE ");
    let paste = text_editor::Edit::Paste(Arc::new("cu".to_string()));
    desk.editor(text_editor::Action::Edit(paste));
    assert!(!desk.is_open());
    let mut desk = Desk::new("SELECT '");
    desk.types("cu");
    assert!(!desk.is_open());
}

#[test]
fn a_click_inserts_and_the_editor_keeps_the_focus() {
    let mut desk = Desk::new("SELECT * FROM orders WHERE ");
    desk.types("cu");
    desk.window.pixels(&Theme::Dark, 1.0);
    let list = desk.window.app.completion.as_ref().unwrap();
    let at = list.found.items.iter().position(|s| s.label == "currency");
    let at = at.expect("currency") as f32;
    // From where the first one is drawn.
    let first = desk.window.visible("orders · int").expect("a line");
    let target = first.center() + iced::Vector::new(0.0, at * datadam::ui::completion::ROW_HEIGHT);
    desk.window.click_at(target);
    assert_eq!(desk.text(), "SELECT * FROM orders WHERE currency");
    desk.types(" ");
    assert_eq!(desk.text(), "SELECT * FROM orders WHERE currency ");
}

#[test]
fn the_wheel_scrolls_the_list_and_not_the_editor() {
    let mut desk = Desk::new("SELECT * FROM orders WHERE ");
    desk.press_with(key::Named::Space, Modifiers::CTRL);
    desk.window.pixels(&Theme::Dark, 1.0);
    let line = desk.window.visible("orders · datetime").expect("a line");
    desk.window.move_to(line.center());
    let delta = mouse::ScrollDelta::Lines { x: 0.0, y: -1.0 };
    let wheel = mouse::Event::WheelScrolled { delta };
    desk.window.send(vec![Event::Mouse(wheel)]);
    let list = desk.window.app.completion.as_ref().expect("still open");
    assert_eq!((list.top, list.chosen), (2.0, 0));
    let up = CompletionMessage::Scroll(mouse::ScrollDelta::Pixels { x: 0.0, y: 900.0 });
    let _ = desk
        .window
        .app
        .update(Message::Completion(desk.tab.into(), up));
    assert_eq!(desk.window.app.completion.as_ref().unwrap().top, 0.0);
}

#[test]
fn undo_takes_an_inserted_suggestion_back_in_one_step() {
    let mut desk = Desk::new("SELECT * FROM ");
    desk.types("cust");
    desk.press(key::Named::Tab);
    let undo = Message::UndoEdit {
        tab: desk.tab,
        redo: false,
    };
    let _ = desk.window.app.update(undo);
    assert_eq!(desk.text(), "SELECT * FROM cust");
    assert!(!desk.is_open());
}

#[test]
fn late_names_come_in_without_moving_the_chosen_line() {
    let mut desk = Desk::without_names(DriverKind::MariaDb, "SELECT * FROM orders WHERE ");
    desk.types("c");
    let list = desk.window.app.completion.as_ref().expect("functions");
    assert!(list.loading);
    assert!(!desk.labels().contains(&"currency"));
    desk.press(key::Named::ArrowDown);
    let chosen = desk.chosen().to_string();
    desk.names(Ok(schema()));
    assert!(desk.labels().contains(&"currency"));
    assert_eq!(desk.chosen(), chosen);
    assert!(!desk.window.app.completion.as_ref().unwrap().loading);
}

#[test]
fn it_says_that_names_are_on_their_way_or_did_not_come() {
    let mut desk = Desk::without_names(DriverKind::MariaDb, "SELECT o.id FROM orders o WHERE o");
    desk.types(".");
    assert!(
        desk.window
            .app
            .completion
            .as_ref()
            .is_some_and(|c| c.loading)
    );
    desk.picture("loading");
    // Nothing to insert, so the keys are for the editor.
    desk.press(key::Named::Tab);
    assert!(desk.text().ends_with("o.    "));

    let mut desk = Desk::without_names(DriverKind::MariaDb, "SELECT * FROM ");
    desk.names(Err("denied".into()));
    desk.types("s");
    let list = desk.window.app.completion.as_ref().expect("the databases");
    assert_eq!(list.error.as_deref(), Some("denied"));
    assert_eq!(desk.labels(), ["shop", "stock"]);
}

#[test]
fn without_a_connection_there_is_still_sql_and_nothing_connects() {
    let mut app = app_with(datadam_core::testing::ports());
    let c = ConnectionConfig::new(DriverKind::MariaDb);
    let conn = c.id;
    app.config.upsert(c);
    let _ = app.update(Message::Do(Action::OpenSql {
        conn,
        database: Some("shop".into()),
        sql: String::new(),
    }));
    let tab = app.active_tab.unwrap();
    let failed = Response::Connected(conn, Err("refused".into()));
    let _ = app.update(Message::Worker(failed));
    let typed = text_editor::Action::Edit(text_editor::Edit::Insert('s'));
    let _ = app.update(Message::Editor(tab, typed));
    let list = app.completion.as_ref().expect("a list");
    assert_eq!(list.found.items[0].label, "SELECT");
    assert!(!list.loading);
    assert!(!app.conns[&conn].is_busy());
}

fn ran(desk: &mut Desk, sql: &str, in_transaction: Option<bool>) {
    desk.answer(Response::QueryDone {
        tab: desk.tab,
        sql: script(Dialect::MySql, sql),
        result: Ok(vec![ResultSet::default()].into()),
        lost_session: false,
        in_transaction,
        session_database: None,
    });
}

#[test]
fn changed_tables_are_loaded_again() {
    let mut desk = Desk::new("");
    let loading = |desk: &Desk| {
        let state = &desk.window.app.conns[&desk.conn];
        assert!(state.schemas.get("shop").is_some(), "the old names stay");
        state.schemas.is_loading("shop")
    };
    ran(&mut desk, "SELECT 1", None);
    assert!(!loading(&desk));
    ran(&mut desk, "ALTER TABLE orders ADD note text", None);
    assert!(loading(&desk));
}

#[test]
fn a_table_in_a_transaction_is_there_after_the_commit() {
    let mut desk = Desk::of(DriverKind::Postgres, "");
    let loading = |desk: &Desk| desk.window.app.conns[&desk.conn].schemas.is_loading("shop");
    ran(&mut desk, "BEGIN; CREATE TABLE t (a int)", Some(true));
    assert!(!loading(&desk), "nobody else sees it yet");
    desk.answer(Response::TransactionEnded {
        tab: desk.tab,
        commit: true,
        result: Ok(()),
        in_transaction: Some(false),
        lost_session: false,
    });
    assert!(loading(&desk));
}

/// After `USE stock` in a tab without a chosen database.
#[test]
fn names_follow_the_database_of_the_session() {
    let mut desk = Desk::new("");
    let none = Message::SetDatabase(desk.tab, DbChoice(None));
    let _ = desk.window.app.update(none);
    desk.answer(Response::QueryDone {
        tab: desk.tab,
        sql: script(Dialect::MySql, "USE stock"),
        result: Ok(vec![ResultSet::default()].into()),
        lost_session: false,
        in_transaction: None,
        session_database: Some(SessionDatabase::In(Some("stock".into()))),
    });
    assert!(
        desk.window.app.conns[&desk.conn]
            .schemas
            .is_loading("stock")
    );
}

#[test]
fn a_refresh_loads_the_names_again() {
    let mut desk = Desk::new("");
    let action = Action::RefreshDatabases(desk.conn);
    let _ = desk.window.app.update(Message::Do(action));
    let schemas = &desk.window.app.conns[&desk.conn].schemas;
    assert!(schemas.get("shop").is_none() && schemas.is_loading("shop"));
}

#[test]
fn a_database_that_a_query_names_is_loaded_too() {
    let mut desk = Desk::new("SELECT * FROM stock");
    desk.types(".");
    let schemas = &desk.window.app.conns[&desk.conn].schemas;
    assert!(schemas.is_loading("stock"));
}

#[test]
fn how_it_looks() {
    let mut desk = Desk::new(
        "SELECT o.id, o.Total\nFROM orders o\nJOIN customers c ON c.id = o.customer_id\nWHERE ",
    );
    desk.types("c");
    desk.picture("columns");
    let mut desk = Desk::new("SELECT * FROM orders WHERE ");
    desk.press_with(key::Named::Space, Modifiers::CTRL);
    for _ in 0..14 {
        desk.press(key::Named::ArrowDown);
    }
    desk.picture("scrolled");
}
