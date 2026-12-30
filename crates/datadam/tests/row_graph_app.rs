//! "Show relations": the tab that draws a row and the rows related to it. The
//! app runs with a fake database, through the worker, in a window without a
//! screen.

use std::sync::Arc;

use datadam::app::{
    Action, ActivePane, App, ConnStatus, Menu, Message, RelationsMessage, RelationsTab, Spot,
    TabKind,
};
use datadam::ui::row_graph::SIZES;
use datadam_core::domain::{
    Cell, ColumnMeta, ConnId, ConnectionConfig, ConnectionMode, DriverKind, ForeignKey,
    IncomingKey, ReferringRows, ResultSet, TableRelations,
};
use datadam_core::error::DbError;
use datadam_core::ports::Ports;
use datadam_core::testing::{FakeConnector, FakeDatabase};
use datadam_core::usecase::row_graph::{Block, BlockId, Content, Part, Rect, Side};
use iced::keyboard::key::Named;
use iced::{Event, Point, Rectangle, Task, window as iced_window};
use iced_test::futures::futures::StreamExt;
use iced_test::runtime::{Action as RuntimeAction, task};

mod window;
use window::{Window, app_with};

const SIZE: (f32, f32) = (1400.0, 900.0);

fn cells(values: &str) -> Vec<Cell> {
    let cell = |v: &str| match v {
        "~" => Cell::Null,
        v => Cell::Text(v.into()),
    };
    values.split('|').map(cell).collect()
}

fn columns(names: &str) -> Vec<ColumnMeta> {
    let column = |name: &str| ColumnMeta {
        name: name.into(),
        type_name: "INT".into(),
        origin: None,
    };
    names.split('|').map(column).collect()
}

fn key(table: &str, column: &str, ref_table: &str, ref_column: &str) -> ForeignKey {
    ForeignKey {
        name: format!("fk_{column}"),
        table: table.into(),
        columns: vec![column.into()],
        ref_database: "shop".into(),
        ref_table: ref_table.into(),
        ref_columns: vec![ref_column.into()],
    }
}

const ORDER: &str = "id|customer_id|status";
const CUSTOMER: &str = "id|name|country_code";
const LINE: &str = "id|order_id|product";

/// Sets what the fake database answers.
struct Shop(FakeDatabase);

impl Shop {
    /// Order 1044 of customer 222 in the US, with seven lines and no refunds.
    fn usual(flavor: DriverKind) -> Self {
        let mut shop = Self(FakeDatabase::with_flavor(flavor));
        shop.0.result = ResultSet {
            columns: columns(ORDER),
            rows: vec![cells("1044|222|new"), cells("1045|~|open")],
            ..ResultSet::default()
        };
        let customer = || key("orders", "customer_id", "customer", "id");
        let country = || key("customer", "country_code", "country", "code");
        let line = || key("order_line", "order_id", "orders", "id");
        let refund = || key("refund", "order_id", "orders", "id");
        shop.keys("orders", "id", vec![customer()], vec![line(), refund()]);
        shop.keys("customer", "id", vec![country()], vec![customer()]);
        shop.keys("country", "code", vec![], vec![country()]);
        shop.keys("order_line", "id", vec![line()], vec![]);
        shop.keys("refund", "id", vec![refund()], vec![]);
        // Changed since the grid read it.
        shop.row("orders: id = 1044", ORDER, "1044|222|shipped");
        shop.row("orders: id = 1045", ORDER, "1045|~|open");
        shop.row("customer: id = 222", CUSTOMER, "222|Grace|US");
        shop.row("country: code = US", "code|full_name", "US|United States");
        let lines: Vec<String> = (1..=7).map(|i| format!("{i}|1044|thing {i}")).collect();
        shop.list("order_line: order_id = 1044", LINE, &lines);
        let orders = ["990|222|paid".into(), "1044|222|shipped".into()];
        shop.list("orders: customer_id = 222", ORDER, &orders);
        shop
    }

    fn keys(&self, table: &str, primary: &str, out: Vec<ForeignKey>, incoming: Vec<ForeignKey>) {
        let database = || "shop".to_string();
        let incoming = incoming.into_iter().map(|key| IncomingKey {
            database: database(),
            key,
        });
        let words = primary.split('|').filter(|w| !w.is_empty());
        let relations = TableRelations {
            primary_key: words.map(Into::into).collect(),
            outgoing: out,
            incoming: incoming.collect(),
        };
        let mut answers = self.0.relations.lock().unwrap();
        answers.insert(format!("shop.{table}"), Ok(relations));
    }

    fn row(&self, wanted: &str, names: &str, values: &str) {
        let row = Some((columns(names), cells(values)));
        let mut answers = self.0.referenced.lock().unwrap();
        answers.insert(format!("shop.{wanted}"), Ok(row));
    }

    fn list(&self, wanted: &str, names: &str, rows: &[String]) {
        let rows = ReferringRows {
            columns: columns(names),
            rows: rows.iter().map(|r| cells(r)).collect(),
            truncated: false,
        };
        let mut answers = self.0.referring.lock().unwrap();
        answers.insert(format!("shop.{wanted}"), Ok(rows));
    }

    fn list_fails(&self, wanted: &str, error: DbError) {
        let mut answers = self.0.referring.lock().unwrap();
        answers.insert(format!("shop.{wanted}"), Err(error));
    }
}

/// A window with the data of `shop.orders`.
struct Desk {
    window: Window,
    db: Arc<FakeDatabase>,
    conn: ConnId,
    grid: u64,
}

impl Desk {
    async fn new(shop: Shop) -> Self {
        Self::with_mode(shop, ConnectionMode::Normal).await
    }

    async fn with_mode(shop: Shop, mode: ConnectionMode) -> Self {
        let db = Arc::new(shop.0);
        let mut app = app_with(Ports {
            connector: Arc::new(FakeConnector::to(db.clone())),
            ..datadam_core::testing::ports()
        });
        app.motion.enabled = false;
        use datadam_core::ports::Database;
        let mut connection = ConnectionConfig::new(db.server_info().flavor);
        connection.name = "Shop".into();
        connection.password = "secret".into();
        connection.mode = mode;
        let conn = connection.id;
        app.config.upsert(connection);
        let mut desk = Self {
            window: Window::new(app, SIZE),
            db,
            conn,
            grid: 0,
        };
        desk.send(Message::Do(Action::OpenData {
            conn,
            database: "shop".into(),
            table: "orders".into(),
        }))
        .await;
        desk.grid = desk.app().active_tab.unwrap();
        desk
    }

    /// With the relations of order 1044 open.
    async fn drawing(shop: Shop) -> Self {
        let mut desk = Self::new(shop).await;
        desk.show_relations(0).await;
        desk
    }

    fn app(&self) -> &App {
        &self.window.app
    }

    async fn show_relations(&mut self, row: usize) {
        let show = Message::Do(Action::ShowRelations(self.grid, row));
        self.send(show).await;
    }

    async fn send(&mut self, message: Message) {
        let task = self.window.app.update(message);
        self.window.tasks.push(task);
        self.settle().await;
    }

    /// Does everything that was asked, and what follows from it.
    async fn settle(&mut self) {
        self.frame();
        while let Some(task) = self.window.tasks.pop() {
            run(&mut self.window, task).await;
            self.frame();
        }
    }

    /// Draws, which tells the app how large the drawing's window is.
    fn frame(&mut self) {
        let redraw = iced_window::Event::RedrawRequested(std::time::Instant::now());
        self.window.send(vec![Event::Window(redraw)]);
    }

    async fn click(&mut self, label: &str) {
        self.click_only(label);
        self.settle().await;
    }

    /// Without doing what the app asks for.
    fn click_only(&mut self, label: &str) {
        let bounds = self.place(label);
        self.window.click_at(bounds.center());
    }

    async fn key(&mut self, key: Named) {
        self.send(Message::NavKey { key, shift: false }).await;
    }

    /// Where a text is in the window, with the scrolling.
    fn place(&mut self, label: &str) -> Rectangle {
        let found = self.window.visible(label);
        found.unwrap_or_else(|| panic!("no {label} in {:?}", self.window.texts()))
    }

    fn shows(&self, label: &str) -> bool {
        self.window.texts().iter().any(|t| t == label)
    }

    fn times(&self, label: &str) -> usize {
        self.window.texts().iter().filter(|t| *t == label).count()
    }

    fn lookups(&self) -> Vec<String> {
        let lookups = self.db.lookups.lock().unwrap();
        lookups.iter().map(|(wanted, _)| wanted.clone()).collect()
    }

    fn menu(&self) -> Option<&Menu> {
        self.app().menu.as_ref().map(|m| &m.menu)
    }

    fn title(&self) -> &str {
        let app = self.app();
        &app.tab(app.active_tab.unwrap()).unwrap().title
    }
}

/// Runs a task to its end; the messages go to the app.
async fn run(window: &mut Window, task: Task<Message>) {
    let Some(mut actions) = task::into_stream(task) else {
        return;
    };
    while let Some(action) = actions.next().await {
        if let RuntimeAction::Output(message) = action {
            let next = window.app.update(message);
            window.tasks.push(next);
        }
    }
}

fn mariadb() -> Shop {
    Shop::usual(DriverKind::MariaDb)
}

#[tokio::test]
#[allow(clippy::disallowed_methods, reason = "the test's own runtime")]
async fn show_relations_is_in_the_menu_of_a_data_row_only() {
    for mode in [
        ConnectionMode::Normal,
        ConnectionMode::ReadOnly,
        ConnectionMode::Cautious,
    ] {
        let mut desk = Desk::with_mode(mariadb(), mode).await;
        let tab = desk.grid;
        let cell = Menu::Cell {
            tab,
            row: 0,
            col: 2,
        };
        desk.send(Message::ShowMenu(cell)).await;
        desk.click("Show relations").await;
        assert_eq!(desk.title(), "orders 1044", "{mode:?}");
        assert!(desk.menu().is_none());
    }

    // The rows of a query can come from several tables.
    let mut desk = Desk::new(mariadb()).await;
    let conn = desk.conn;
    desk.send(Message::Do(Action::OpenSql {
        conn,
        database: None,
        sql: "SELECT * FROM orders".into(),
    }))
    .await;
    let tab = desk.app().active_tab.unwrap();
    desk.send(Message::Run { tab, script: true }).await;
    let cell = Menu::Cell {
        tab,
        row: 0,
        col: 0,
    };
    desk.send(Message::ShowMenu(cell)).await;
    assert!(desk.shows("Copy value"));
    assert!(!desk.shows("Show relations"));
}

#[tokio::test]
#[allow(clippy::disallowed_methods, reason = "the test's own runtime")]
async fn opens_a_tab_titled_with_the_key() {
    let mut desk = Desk::new(mariadb()).await;
    let show = Message::Do(Action::ShowRelations(desk.grid, 0));
    let task = desk.window.app.update(show);
    // The row is there at once, as the grid has it.
    assert!(desk.shows("new"));
    assert_eq!(desk.title(), "orders");
    desk.window.tasks.push(task);
    desk.settle().await;

    assert_eq!(desk.title(), "orders 1044");
    assert_eq!(desk.app().tabs.len(), 2);
    assert!(desk.shows("shipped"), "read again");
    for text in ["customer", "Grace", "order_line", "7 rows", "thing 5"] {
        assert!(desk.shows(text), "{text}");
    }
    assert!(desk.shows("No rows in: refund"));
    assert!(!desk.shows("thing 6"));
    assert_eq!(desk.times("customer_id"), 2, "the column and its line");

    // It starts in the middle, with what it refers to on the left.
    let start = desk.place("orders").center();
    let drawing = desk.app().pointer.bounds();
    assert!((start.x - drawing.width * 0.61).abs() < 120.0, "{start:?}");
    assert!(desk.place("customer").x < start.x);
    assert!(desk.place("order_line").x > start.x);
}

#[tokio::test]
#[allow(clippy::disallowed_methods, reason = "the test's own runtime")]
async fn same_row_goes_to_the_open_tab() {
    let mut desk = Desk::drawing(mariadb()).await;
    let first = desk.app().active_tab;
    desk.send(Message::Do(Action::ActivateTab(desk.grid))).await;
    desk.show_relations(0).await;
    assert_eq!(desk.app().active_tab, first);
    assert_eq!(desk.app().tabs.len(), 2);
    // Another row gets its own.
    desk.show_relations(1).await;
    assert_eq!(desk.app().tabs.len(), 3);
    assert_eq!(desk.title(), "orders 1045");
    // Small as it is, it starts in the middle too.
    let start = desk.place("orders");
    assert!((600.0..800.0).contains(&start.x), "{start:?}");
    assert!((250.0..450.0).contains(&start.y), "{start:?}");
}

#[tokio::test]
#[allow(clippy::disallowed_methods, reason = "the test's own runtime")]
async fn click_grows_and_folds() {
    let mut desk = Desk::drawing(mariadb()).await;
    assert!(!desk.shows("country"));
    // Anywhere on the block.
    desk.click("Grace").await;
    assert!(desk.shows("country"));
    assert!(desk.shows("United States"));
    assert_eq!(
        desk.times("orders"),
        2,
        "the row, and the customer's orders"
    );

    let asked = desk.lookups().len();
    desk.click("Grace").await;
    assert!(!desk.shows("country"));
    desk.click("Grace").await;
    assert!(desk.shows("country"));
    assert_eq!(desk.lookups().len(), asked, "it was kept");
}

#[tokio::test]
#[allow(clippy::disallowed_methods, reason = "the test's own runtime")]
async fn relations_of_a_table_are_asked_once_until_refresh() {
    let mut desk = Desk::drawing(mariadb()).await;
    let times = |desk: &Desk| {
        let lookups = desk.lookups();
        lookups.iter().filter(|l| *l == "shop.orders").count()
    };
    desk.show_relations(1).await;
    assert_eq!(times(&desk), 1);
    desk.send(Message::Do(Action::RefreshDatabases(desk.conn)))
        .await;
    let tab = desk.app().active_tab.unwrap();
    desk.send(Message::Do(Action::CloseTab(tab))).await;
    desk.show_relations(1).await;
    assert_eq!(times(&desk), 2);
}

#[tokio::test]
#[allow(clippy::disallowed_methods, reason = "the test's own runtime")]
async fn failed_relations_are_asked_again() {
    let shop = mariadb();
    let answers = shop.0.relations.clone();
    let failure = Err(DbError::Other("No access".into()));
    let good = answers
        .lock()
        .unwrap()
        .insert("shop.orders".into(), failure);
    let mut desk = Desk::drawing(shop).await;
    assert!(desk.shows("No access"));
    answers
        .lock()
        .unwrap()
        .insert("shop.orders".into(), good.unwrap());
    desk.click("Try again").await;
    assert!(!desk.shows("No access"));
    assert!(desk.shows("Grace"));
}

#[tokio::test]
#[allow(clippy::disallowed_methods, reason = "the test's own runtime")]
async fn clicked_block_stays_on_the_same_spot() {
    let shop = mariadb();
    // So many orders that everything else moves down.
    let orders: Vec<String> = (1..6).map(|i| format!("{i}|222|paid {i}")).collect();
    shop.list("orders: customer_id = 222", ORDER, &orders);
    let columns: Vec<String> = (0..8).map(|i| format!("c{i}")).collect();
    let columns = columns.join("|");
    shop.row("country: code = US", &columns, &columns);
    let mut desk = Desk::drawing(shop).await;
    let customer = desk.place("customer");
    desk.click_only("customer");
    assert_eq!(desk.place("customer"), customer, "before the answers");
    // Each answer moves the others, not this one.
    while let Some(task) = desk.window.tasks.pop() {
        run(&mut desk.window, task).await;
        desk.frame();
        assert_eq!(desk.place("customer"), customer);
    }
    assert!(desk.shows("country"));

    desk.click("customer").await;
    assert_eq!(desk.place("customer"), customer, "folded in");

    // Also after scrolling, and for a block that grows itself.
    let list = desk.place("order_line");
    desk.window.move_to(list.center());
    let delta = iced::mouse::ScrollDelta::Pixels { x: 60.0, y: 20.0 };
    let scroll = Event::Mouse(iced::mouse::Event::WheelScrolled { delta });
    // The drawing grew to the left, so that there is something to scroll.
    desk.click("customer").await;
    desk.window.move_to(list.center());
    let before = desk.place("customer");
    desk.window.send(vec![scroll]);
    desk.settle().await;
    let list = desk.place("order_line");
    assert_ne!(desk.place("customer"), before, "it scrolled");
    desk.click("Show more").await;
    assert!(desk.shows("thing 7"));
    assert_eq!(desk.place("order_line"), list);
}

#[tokio::test]
#[allow(clippy::disallowed_methods, reason = "the test's own runtime")]
async fn list_line_opens_its_row() {
    let mut desk = Desk::drawing(mariadb()).await;
    let line = desk.place("thing 2");
    desk.click("thing 2").await;
    assert_eq!(desk.times("thing 2"), 2, "the line, and the row");
    assert_eq!(desk.times("order_line"), 2);
    assert_eq!(desk.window.visible_all("thing 2")[0], line);
    // The second click takes it away.
    desk.window.click_at(line.center());
    desk.settle().await;
    assert_eq!(desk.times("thing 2"), 1);
}

#[tokio::test]
#[allow(clippy::disallowed_methods, reason = "the test's own runtime")]
async fn click_on_a_marked_line_scrolls_to_its_block() {
    let shop = mariadb();
    // Far more orders than fit.
    let mut orders: Vec<String> = (1..50).map(|i| format!("{i}|222|paid {i}")).collect();
    orders.insert(40, "1044|222|shipped here".into());
    shop.list("orders: customer_id = 222", ORDER, &orders);
    let mut desk = Desk::drawing(shop).await;
    desk.click("customer").await;
    desk.window.size.width = 1000.0;
    desk.settle().await;
    let list = desk.list_of("orders");
    for _ in 0..9 {
        desk.press(list, Spot::Part(Part::ShowMore)).await;
    }
    desk.scroll_to("shipped here").await;
    assert!(desk.window.visible("shipped").is_none(), "out of sight");
    let asked = desk.lookups().len();
    desk.click("shipped here").await;
    assert!(desk.window.visible("shipped").is_some());
    assert_eq!(desk.lookups().len(), asked);
}

#[tokio::test]
#[allow(clippy::disallowed_methods, reason = "the test's own runtime")]
async fn one_failing_block_offers_try_again() {
    let shop = mariadb();
    let list = "order_line: order_id = 1044";
    shop.list_fails(list, DbError::Other("Table is locked".into()));
    let mut desk = Desk::drawing(shop).await;
    assert!(desk.shows("Table is locked"));
    assert!(desk.shows("Grace"), "the others are there");
    let toasts = &desk.app().toasts;
    assert!(toasts.iter().all(|t| !t.body.contains("locked")));

    let rows = ReferringRows {
        columns: columns(LINE),
        rows: vec![cells("1|1044|thing 1")],
        truncated: false,
    };
    let answers = desk.db.referring.clone();
    answers
        .lock()
        .unwrap()
        .insert(format!("shop.{list}"), Ok(rows));
    desk.click("Try again").await;
    assert!(desk.shows("thing 1"));
    assert!(desk.shows("1 row"));
    let lookups = desk.db.lookups.lock().unwrap();
    let limits: Vec<_> = lookups.iter().filter(|l| l.0.ends_with(list)).collect();
    let limits: Vec<_> = limits.iter().map(|l| l.1.unwrap().as_secs()).collect();
    assert_eq!(limits, [10, 60]);
}

#[tokio::test]
#[allow(clippy::disallowed_methods, reason = "the test's own runtime")]
async fn timeout_text_names_the_column_only_for_postgres_lists() {
    let slow = || DbError::TimedOut("stopped".into());
    let list = "order_line: order_id = 1044";
    let texts = async |flavor| {
        let shop = Shop::usual(flavor);
        shop.list_fails(list, slow());
        let customer = "shop.customer: id = 222".to_string();
        shop.0
            .referenced
            .lock()
            .unwrap()
            .insert(customer, Err(slow()));
        let desk = Desk::drawing(shop).await;
        assert!(desk.shows("shipped"), "the rest is there");
        let texts = desk.window.texts();
        let texts = texts.into_iter().filter(|t| t.contains("longer"));
        texts.collect::<Vec<_>>()
    };
    let plain = "Took longer than 10 seconds.";
    let hint = "Took longer than 10 seconds. Maybe order_id has no index.";
    assert_eq!(texts(DriverKind::MariaDb).await, [plain, plain]);
    assert_eq!(texts(DriverKind::MySql).await, [plain, plain]);
    // The row of the customer is found by its primary key.
    let mut postgres = texts(DriverKind::Postgres).await;
    postgres.sort();
    assert_eq!(postgres, [plain, hint]);
}

#[tokio::test]
#[allow(clippy::disallowed_methods, reason = "the test's own runtime")]
async fn late_answer_for_a_closed_tab_is_dropped() {
    let mut desk = Desk::new(mariadb()).await;
    let task = desk
        .window
        .app
        .update(Message::Do(Action::ShowRelations(desk.grid, 0)));
    let tab = desk.app().active_tab.unwrap();
    let _ = desk.window.app.update(Message::Do(Action::CloseTab(tab)));
    desk.window.tasks.push(task);
    desk.settle().await;
    assert_eq!(desk.app().tabs.len(), 1);
    assert_eq!(desk.lookups(), ["shop.orders"], "nothing else is asked");

    // One that is folded in: the rest still gets its turn.
    desk.show_relations(0).await;
    desk.click_only("customer");
    desk.click_only("customer");
    desk.settle().await;
    assert!(!desk.shows("country"));
    desk.click("customer").await;
    assert!(desk.shows("United States"));
    assert!(
        !desk
            .app()
            .tab(desk.app().active_tab.unwrap())
            .unwrap()
            .kind
            .is_busy()
    );
}

#[tokio::test]
#[allow(clippy::disallowed_methods, reason = "the test's own runtime")]
async fn open_table_filters_on_the_row_or_the_key() {
    let mut desk = Desk::drawing(mariadb()).await;
    let relations = desk.app().active_tab.unwrap();
    // From left to right: the customer, the order and its lines.
    let mut buttons = desk.window.visible_all("Open table");
    buttons.sort_by(|a, b| a.x.total_cmp(&b.x));
    assert_eq!(buttons.len(), 3, "not on the tables without rows");
    let expected = [
        ("customer", "`id` = '222'"),
        ("orders", "`id` = '1044'"),
        ("order_line", "`order_id` = '1044'"),
    ];
    for (button, (table, filter)) in buttons.into_iter().zip(expected) {
        desk.send(Message::Do(Action::ActivateTab(relations))).await;
        desk.window.click_at(button.center());
        desk.settle().await;
        let tab = desk.app().active_tab.unwrap();
        let data = desk.app().data_tab(tab).expect("a data tab");
        assert_eq!((data.table.as_str(), data.filter.as_str()), (table, filter));
    }
    let executed = desk.db.executed.lock().unwrap();
    let last = executed.last().unwrap();
    assert!(last.contains("shop.order_line WHERE `order_id` = '1044'"));
}

#[tokio::test]
#[allow(clippy::disallowed_methods, reason = "the test's own runtime")]
async fn copy_value_from_a_block() {
    let mut desk = Desk::drawing(mariadb()).await;
    for value in ["Grace", "thing 3"] {
        let place = desk.place(value);
        desk.window.move_to(place.center());
        let press = iced::mouse::Event::ButtonPressed(iced::mouse::Button::Right);
        desk.window.send(vec![Event::Mouse(press)]);
        desk.settle().await;
        assert!(desk.menu().is_some());
        desk.window.sent.clear();
        desk.click("Copy value").await;
        let copied = |m: &Message| matches!(m, Message::Copy(text, _) if text == value);
        assert!(desk.window.sent.iter().any(copied), "{value}");
        assert!(desk.menu().is_none());
    }
    assert!(!desk.shows("country"), "it is not a click on the block");
}

#[tokio::test]
#[allow(clippy::disallowed_methods, reason = "the test's own runtime")]
async fn arrows_and_enter_work_in_the_drawing_and_tab_leaves_it() {
    let mut desk = Desk::drawing(mariadb()).await;
    assert_eq!(desk.app().active_pane(), ActivePane::Drawing);
    // The first key only shows where it is: at the start.
    desk.key(Named::ArrowLeft).await;
    desk.key(Named::ArrowLeft).await;
    desk.key(Named::Enter).await;
    assert!(desk.shows("country"), "the customer was unfolded");
    desk.key(Named::Enter).await;
    assert!(!desk.shows("country"));

    // To the lines: down from the button in the header.
    desk.key(Named::ArrowRight).await;
    desk.key(Named::ArrowRight).await;
    for _ in 0..2 {
        desk.key(Named::ArrowDown).await;
    }
    desk.key(Named::Enter).await;
    assert_eq!(desk.times("thing 2"), 2);
    // On to "Show more".
    for _ in 0..4 {
        desk.key(Named::ArrowDown).await;
    }
    desk.key(Named::Enter).await;
    assert!(desk.shows("thing 7"));
    // Up again to "Open table".
    for _ in 0..7 {
        desk.key(Named::ArrowUp).await;
    }
    desk.key(Named::Enter).await;
    let tab = desk.app().active_tab.unwrap();
    assert_eq!(desk.app().data_tab(tab).unwrap().table, "order_line");

    let mut desk = Desk::drawing(mariadb()).await;
    desk.key(Named::Tab).await;
    assert_eq!(desk.app().active_pane(), ActivePane::Navigator);
    desk.key(Named::Tab).await;
    assert_eq!(desk.app().active_pane(), ActivePane::Drawing);
}

#[tokio::test]
#[allow(clippy::disallowed_methods, reason = "the test's own runtime")]
async fn the_keyboard_scrolls_along() {
    let shop = mariadb();
    let names: Vec<String> = (0..200).map(|i| format!("c{i}")).collect();
    let values: Vec<String> = (0..200).map(|i| format!("v{i}")).collect();
    let wide = (names.join("|"), values.join("|"));
    shop.row("customer: id = 222", &wide.0, &wide.1);
    let mut desk = Desk::drawing(shop).await;
    desk.click("Show all 200 columns").await;
    assert!(desk.window.visible("v199").is_none());
    // From "Open table" to the button below all columns.
    desk.key(Named::ArrowDown).await;
    desk.key(Named::ArrowUp).await;
    desk.key(Named::ArrowDown).await;
    assert!(desk.window.visible("v199").is_some());
    assert!(desk.window.visible("Show fewer").is_some());
    desk.key(Named::Enter).await;
    assert!(desk.window.visible("Show all 200 columns").is_some());
}

#[tokio::test]
#[allow(clippy::disallowed_methods, reason = "the test's own runtime")]
async fn deleting_the_connection_closes_the_tab() {
    let mut desk = Desk::drawing(mariadb()).await;
    desk.send(Message::Do(Action::DeleteConnection(desk.conn)))
        .await;
    assert!(desk.app().tabs.is_empty());
}

#[tokio::test]
#[allow(clippy::disallowed_methods, reason = "the test's own runtime")]
async fn without_a_connection_what_is_there_stays() {
    let mut desk = Desk::drawing(mariadb()).await;
    desk.send(Message::Do(Action::Disconnect(desk.conn))).await;
    assert!(desk.shows("Grace"));
    // Growing connects again.
    desk.click("customer").await;
    assert!(desk.shows("United States"));

    // And says so when that fails, without trying for every lookup.
    desk.send(Message::Do(Action::Disconnect(desk.conn))).await;
    // The first of the customer's orders wants its lines and its refunds.
    let (tab, list) = (desk.app().active_tab.unwrap(), desk.list_of("orders"));
    let open = RelationsMessage::Press(list, Spot::Part(Part::Line(0)));
    let _ = desk.window.app.update(Message::Relations(tab, open));
    assert!(!desk.shows("Try again"));
    let refused = Err("Connection refused".to_string());
    let answer = datadam::worker::Response::Connected(desk.conn, refused);
    desk.send(Message::Worker(answer)).await;
    assert_eq!(desk.times("Try again"), 2);
    assert!(desk.shows("Grace"));
    let state = &desk.app().conns[&desk.conn];
    assert!(matches!(state.status, ConnStatus::Failed(_)));
    let tab = desk.app().active_tab.unwrap();
    assert!(!desk.app().tab(tab).unwrap().kind.is_busy());
}

#[tokio::test]
#[allow(clippy::disallowed_methods, reason = "the test's own runtime")]
async fn disconnecting_does_not_connect_again_for_what_waits() {
    let shop = mariadb();
    // More than run at the same time.
    let lists = (0..9).map(|i| key(&format!("list{i}"), "order_id", "orders", "id"));
    shop.keys("orders", "id", vec![], lists.collect());
    let mut desk = Desk::new(shop).await;
    let show = Message::Do(Action::ShowRelations(desk.grid, 0));
    let task = desk.window.app.update(show);
    desk.window.tasks.push(task);
    // The keys of the table, then the row itself.
    for _ in 0..2 {
        for task in std::mem::take(&mut desk.window.tasks) {
            run(&mut desk.window, task).await;
        }
    }
    // The first lookups are on their way when the user disconnects.
    let running = std::mem::take(&mut desk.window.tasks);
    desk.send(Message::Do(Action::Disconnect(desk.conn))).await;
    desk.window.tasks = running;
    desk.settle().await;
    let state = &desk.app().conns[&desk.conn];
    assert!(matches!(state.status, ConnStatus::Disconnected));
    assert_eq!(desk.times("Try again"), 9);
}

#[tokio::test]
#[allow(clippy::disallowed_methods, reason = "the test's own runtime")]
async fn block_size_holds_with_long_values() {
    let shop = mariadb();
    let long = "a_very_long_name_".repeat(12);
    let names: Vec<String> = (0..200).map(|i| format!("{long}{i}")).collect();
    let text = format!("first line {}\nsecond line\nthird", "W".repeat(300));
    let values: Vec<String> = (0..200).map(|i| format!("{i} {text}")).collect();
    shop.row("customer: id = 222", &names.join("|"), &values.join("|"));
    let lines: Vec<String> = (1..=5).map(|i| format!("{i}|1044|{text}")).collect();
    shop.list("order_line: order_id = 1044", LINE, &lines);
    let error = "Something went wrong with a lot of words ".repeat(20);
    let failure = DbError::Other(error);
    shop.list_fails("refund: order_id = 1044", failure);
    let mut desk = Desk::drawing(shop).await;
    assert_eq!(desk.measured_blocks(), 4);
    desk.click("Show all 200 columns").await;
    assert_eq!(desk.measured_blocks(), 4);
    assert!(desk.shows("Show fewer"));
}

impl Desk {
    fn relations(&self) -> &RelationsTab {
        let app = self.app();
        match &app.tab(app.active_tab.unwrap()).unwrap().kind {
            TabKind::Relations(relations) => relations,
            _ => panic!("not a drawing"),
        }
    }

    fn list_of(&self, table: &str) -> BlockId {
        let blocks = self.relations().graph.blocks().iter();
        let list = |b: &&Block| b.table == table && matches!(b.content, Content::List(_));
        blocks.clone().find(list).expect("a list").id
    }

    async fn press(&mut self, block: BlockId, spot: Spot) {
        let tab = self.app().active_tab.unwrap();
        let press = RelationsMessage::Press(block, spot);
        self.send(Message::Relations(tab, press)).await;
    }

    /// Compares the blocks that are drawn with what the layout counted on, and
    /// says how many there are.
    fn measured_blocks(&mut self) -> usize {
        let tab = self.app().active_tab.unwrap();
        let relations = self.relations();
        let blocks = relations.graph.blocks().iter();
        let shown = blocks.zip(&relations.layout.blocks);
        let shown: Vec<_> = shown.map(|(b, r)| (b.id, r.width, r.height)).collect();
        let mut measured = 0;
        for (id, width, height) in shown {
            let id = datadam::ui::row_graph::block_id(tab, id);
            let Some(block) = self.window.with_id(id) else {
                continue;
            };
            measured += 1;
            assert_eq!((block.width, block.height), (width, height));
            assert_eq!(width, SIZES.width);
            // Everything in it is inside it.
            for text in self.window.texts_in(block) {
                assert!(text.y + text.height <= block.y + block.height + 0.5);
                assert!(text.height < SIZES.message, "{text:?}");
            }
        }
        measured
    }
}

#[tokio::test]
#[allow(clippy::disallowed_methods, reason = "the test's own runtime")]
async fn a_full_drawing_says_so() {
    let shop = mariadb();
    let lines: Vec<String> = (1..=50).map(|i| format!("{i}|1044|thing {i}")).collect();
    shop.list("order_line: order_id = 1044", LINE, &lines);
    // Every line leads to 20 other tables.
    let to = |i| key("order_line", &format!("k{i}"), &format!("t{i}"), "id");
    shop.keys("order_line", "id", (0..20).map(to).collect(), vec![]);
    let names: Vec<String> = (0..20).map(|i| format!("k{i}")).collect();
    let names = format!("{LINE}|{}", names.join("|"));
    let row = |n: i32| {
        let keys: Vec<String> = (0..20).map(|i| format!("{}", n * 100 + i)).collect();
        format!("{n}|1044|thing {n}|{}", keys.join("|"))
    };
    let lines: Vec<String> = (1..=50).map(row).collect();
    shop.list("order_line: order_id = 1044", &names, &lines);
    let mut desk = Desk::drawing(shop).await;
    let full = "This drawing is full (200 blocks). Fold something in to look further.";
    assert!(!desk.shows(full));
    let list = desk.list_of("order_line");
    desk.press(list, Spot::Part(Part::ShowMore)).await;
    for line in 0..10 {
        desk.press(list, Spot::Part(Part::Line(line))).await;
    }
    assert!(desk.shows(full));
}

impl Desk {
    /// Scrolls until a text that is in the drawing is in view.
    async fn scroll_to(&mut self, label: &str) {
        let to_the_left = iced::mouse::ScrollDelta::Pixels { x: 2000.0, y: 0.0 };
        self.window.move_to(Point::new(900.0, 400.0));
        let scroll = iced::mouse::Event::WheelScrolled { delta: to_the_left };
        self.window.send(vec![Event::Mouse(scroll)]);
        self.frame();
        for step in 0..200 {
            // Well in view: the scroll bars are at the edges.
            let found = self.window.visible(label);
            if found.is_some_and(|r| (120.0..680.0).contains(&r.y)) {
                return;
            }
            self.window.move_to(Point::new(900.0, 400.0));
            // Down to the end, then up again.
            let y = if step < 100 { -120.0 } else { 120.0 };
            let delta = iced::mouse::ScrollDelta::Pixels { x: 0.0, y };
            let scroll = iced::mouse::Event::WheelScrolled { delta };
            self.window.send(vec![Event::Mouse(scroll)]);
            self.frame();
        }
        panic!("{label} is not in the drawing");
    }
}

impl Desk {
    /// Where a block is. In a drawing
    /// that is not scrolled this is also its place in the window.
    fn block(&mut self, wanted: impl Fn(&Block) -> bool) -> Rectangle {
        let tab = self.app().active_tab.unwrap();
        let mut blocks = self.relations().graph.blocks().iter();
        let id = blocks.find(|b| wanted(b)).expect("the block").id;
        let id = datadam::ui::row_graph::block_id(tab, id);
        self.window.with_id(id).expect("it is drawn")
    }
}

#[tokio::test]
#[allow(clippy::disallowed_methods, reason = "the test's own runtime")]
async fn tables_without_rows_are_only_a_text() {
    let mut heights = Vec::new();
    for count in [1, 3, 15] {
        let shop = mariadb();
        let empty = |i| key(&format!("empty_table_{i}"), "order_id", "orders", "id");
        shop.keys("orders", "id", vec![], (0..count).map(empty).collect());
        let mut desk = Desk::drawing(shop).await;
        let block = desk.block(|b| matches!(b.content, Content::Empty(_)));
        // Nothing but the names, with the same space above and below.
        let texts = desk.window.texts_in(block);
        let [text] = texts[..] else {
            panic!("{texts:?}");
        };
        let above = text.y - block.y;
        let below = block.y + block.height - text.y - text.height;
        assert!((4.0..=9.0).contains(&above), "{above} above");
        assert!((above - below).abs() <= 1.5, "{above} above, {below} below");
        heights.push(block.height);
    }
    // One line, two lines, and never more than three.
    assert!(heights[0] < 32.0, "{heights:?}");
    assert!(heights[0] < heights[1] && heights[1] < heights[2]);
    assert!(heights[2] < 64.0, "{heights:?}");
}

#[tokio::test]
#[allow(clippy::disallowed_methods, reason = "the test's own runtime")]
async fn no_scroll_bar_when_the_blocks_fit() {
    let mut desk = Desk::drawing(mariadb()).await;
    let bars = |desk: &Desk| {
        let RelationsTab { canvas, view, .. } = desk.relations();
        (canvas.width > view.width, canvas.height > view.height)
    };
    assert_eq!(bars(&desk), (false, false), "in an ordinary window");
    // As narrow as the blocks, so that their margin does not fit.
    let blocks = desk.relations().layout.width - 2.0 * SIZES.margin;
    for (spare, bar) in [(4.0, false), (-8.0, true)] {
        // The navigator beside it gets wider and narrower along.
        for _ in 0..8 {
            let more = blocks + spare - desk.relations().view.width;
            desk.window.size.width += more;
            desk.settle().await;
        }
        let width = desk.relations().view.width;
        assert!((width - blocks - spare).abs() < 1.0, "{width} wide");
        assert_eq!(bars(&desk).0, bar, "{spare} to spare");
        let customer = desk.place("customer");
        desk.key(Named::ArrowLeft).await;
        desk.key(Named::ArrowLeft).await;
        let moved = desk.place("customer") != customer;
        assert_eq!(moved, bar, "the keyboard scrolls only when it has to");
    }
    // What grew out of view can be scrolled to.
    desk.window.size.width = SIZE.0;
    desk.settle().await;
    desk.click("customer").await;
    assert!(bars(&desk).0);
}

#[tokio::test]
#[allow(clippy::disallowed_methods, reason = "the test's own runtime")]
async fn values_use_the_room_there_is() {
    let shop = mariadb();
    let mail = "grace.hopper@navy.example";
    let customer = format!("222|Grace|Arlington|{mail}");
    shop.row("customer: id = 222", "id|name|city|email", &customer);
    let wordy = "a value with many words that goes on and on and on";
    let lines = [format!("1|1044|{wordy}"), format!("2|1044|x{mail}")];
    shop.list("order_line: order_id = 1044", LINE, &lines);
    let mut desk = Desk::drawing(shop).await;
    assert!(desk.shows(mail), "{:?}", desk.window.texts());
    assert!(desk.shows(&format!("x{mail}")));
    // What does not fit is cut at the edge of the block, not before.
    let texts = desk.window.texts();
    let cut = |t: &&String| t.starts_with("a value") && t.ends_with('…');
    let value = desk.place(texts.iter().find(cut).expect("too long"));
    let block = desk.block(|b| b.table == "order_line");
    let left = block.x + block.width - (value.x + value.width);
    assert!((8.0..20.0).contains(&left), "{left} left");
}

#[tokio::test]
#[allow(clippy::disallowed_methods, reason = "the test's own runtime")]
async fn name_of_a_key_leaves_its_line_and_arrow_in_view() {
    for name in ["buyer", "customer_id", "customer_identification_number"] {
        let shop = mariadb();
        let customer = key("orders", name, "customer", "id");
        shop.keys("orders", "id", vec![customer], vec![]);
        let names = format!("id|{name}|status");
        shop.row("orders: id = 1044", &names, "1044|222|shipped");
        let mut desk = Desk::drawing(shop).await;
        let from = desk.block(|b| b.table == "customer");
        let to = desk.block(|b| b.table == "orders");
        let (from, to) = (from.x + from.width, to.x);
        let mut texts = desk.window.texts();
        texts.sort();
        texts.dedup();
        let mut labels = Vec::new();
        for text in texts {
            let start: String = text.trim_end_matches('…').into();
            if !start.is_empty() && name.starts_with(&start) {
                labels.extend(desk.window.visible_all(&text));
            }
        }
        // Not the one that is a column of the row.
        labels.retain(|l| l.x > from && l.x < to);
        let [label] = labels[..] else {
            panic!("{name}: {labels:?}");
        };
        assert!(label.x - from >= 24.0, "{name}: {label:?} from {from}");
        assert!(to - label.x - label.width >= 24.0, "{name}: {label:?}");
        if name.len() > 20 {
            let differ = |a: &window::Pixels, b: &window::Pixels| {
                let all = Rectangle::with_size(iced::Size::new(SIZE.0, SIZE.1));
                let (a, b) = (a.part(all), b.part(all));
                a.iter().zip(&b).filter(|(a, b)| a != b).count()
            };
            let before = desk.window.pixels(&iced::Theme::Light, 1.0);
            desk.window.move_to(label.center());
            let after = desk.window.pixels(&iced::Theme::Light, 1.0);
            assert!(differ(&before, &after) > 1000, "a tooltip with all of it");
        }
    }
}

/// The answers of a server that is slow with the keys of a table: they come
/// after what happens next.
async fn late(desk: &mut Desk) -> Vec<Message> {
    let mut messages = Vec::new();
    for task in std::mem::take(&mut desk.window.tasks) {
        let mut actions = task::into_stream(task).expect("something to do");
        while let Some(action) = actions.next().await {
            if let RuntimeAction::Output(message) = action {
                messages.push(message);
            }
        }
    }
    messages
}

#[tokio::test]
#[allow(clippy::disallowed_methods, reason = "the test's own runtime")]
async fn late_keys_do_not_refill_a_cache_that_was_cleared() {
    for disconnect in [true, false] {
        let mut desk = Desk::new(mariadb()).await;
        let show = Message::Do(Action::ShowRelations(desk.grid, 0));
        let task = desk.window.app.update(show);
        desk.window.tasks.push(task);
        let answers = late(&mut desk).await;
        assert_eq!(answers.len(), 1, "the keys of its table");

        let conn = desk.conn;
        desk.send(Message::Do(if disconnect {
            Action::Disconnect(conn)
        } else {
            Action::RefreshDatabases(conn)
        }))
        .await;
        for answer in answers {
            desk.send(answer).await;
        }
        let kept = &desk.app().conns[&conn].relations;
        let orders = ("shop".to_string(), "orders".to_string());
        assert!(!kept.contains_key(&orders), "disconnect: {disconnect}");
        // What was drawn before a refresh may use it.
        assert_eq!(desk.shows("order_line"), !disconnect);

        // By now the table has no keys: another server, or they were dropped.
        let keys = TableRelations {
            primary_key: vec!["id".into()],
            ..TableRelations::default()
        };
        let answers = desk.db.relations.clone();
        answers
            .lock()
            .unwrap()
            .insert("shop.orders".into(), Ok(keys));
        let grid = desk.grid;
        desk.send(Message::Do(Action::ActivateTab(grid))).await;
        desk.show_relations(1).await;
        assert!(desk.shows("No foreign keys to or from this table"));
    }
}

#[tokio::test]
#[allow(clippy::disallowed_methods, reason = "the test's own runtime")]
async fn the_grid_has_the_keyboard_after_a_drawing() {
    let mut desk = Desk::new(mariadb()).await;
    let grid = desk.grid;
    desk.send(Message::PaneClicked(ActivePane::Grid)).await;
    desk.show_relations(0).await;
    assert_eq!(desk.app().active_pane(), ActivePane::Drawing);
    let drawing = desk.app().active_tab.unwrap();
    desk.send(Message::Do(Action::ActivateTab(grid))).await;
    assert_eq!(desk.app().active_pane(), ActivePane::Grid);
    desk.send(Message::Do(Action::ActivateTab(drawing))).await;
    assert_eq!(desk.app().active_pane(), ActivePane::Drawing);

    // "Open table" with Enter: the next Enter is for the new tab.
    let list = desk.list_of("order_line");
    desk.press(list, Spot::OpenTable).await;
    assert_ne!(desk.app().active_tab, Some(drawing));
    assert_eq!(desk.app().active_pane(), ActivePane::Grid);
    // Tab goes on from there.
    desk.key(Named::Tab).await;
    assert_eq!(desk.app().active_pane(), ActivePane::Navigator);
}

#[tokio::test]
#[allow(clippy::disallowed_methods, reason = "the test's own runtime")]
async fn resizing_the_window_does_not_lose_the_place() {
    let mut desk = Desk::drawing(mariadb()).await;
    for width in [1361.0, 1250.0, 1400.0] {
        desk.window.size.width = width;
        desk.settle().await;
        let relations = desk.relations();
        let (view, start) = (relations.view, relations.layout.blocks[0]);
        let off = view.center().x - start.center().x;
        assert!(off.abs() <= 1.0, "{width} wide: {off} from the middle");
        // A click grows the drawing from the same spot.
        let customer = desk.place("customer");
        desk.click("customer").await;
        assert_eq!(desk.place("customer"), customer, "{width} wide");
        desk.click("customer").await;
        assert_eq!(desk.place("customer"), customer, "{width} wide");
    }
}

#[tokio::test]
#[allow(clippy::disallowed_methods, reason = "the test's own runtime")]
async fn the_keyboard_shows_on_every_block() {
    let mut desk = Desk::drawing(mariadb()).await;
    let blocks: Vec<(BlockId, String)> = {
        let blocks = desk.relations().graph.blocks().iter();
        blocks.map(|b| (b.id, format!("{:?}", b.content))).collect()
    };
    assert_eq!(blocks.len(), 4);
    let themes = [iced::Theme::Light, iced::Theme::Dark];
    let plain = themes.clone().map(|t| desk.window.pixels(&t, 1.0));
    let mut seen = std::collections::HashSet::new();
    // The start, the two on the right from top to bottom, and the customer.
    let down = std::iter::repeat_n(Named::ArrowDown, 20);
    let keys = [Named::ArrowLeft, Named::ArrowLeft, Named::ArrowRight];
    for key in keys.into_iter().chain([Named::ArrowRight]).chain(down) {
        desk.key(key).await;
        let (id, _) = desk.relations().current().expect("in a block");
        let place = desk.block(|b| b.id == id);
        for (theme, plain) in themes.iter().zip(&plain) {
            let now = desk.window.pixels(theme, 1.0);
            let changed = now.part(place) != plain.part(place);
            assert!(changed, "{id:?}, {theme}");
        }
        seen.insert(id);
    }
    assert_eq!(seen.len(), blocks.len(), "{blocks:?}");
}

/// Every name of a key can be read: no block or other name is over it, and it
/// is on its own line.
fn check_names(desk: &Desk) -> usize {
    let relations = desk.relations();
    let rectangle = |r: &Rect| Rectangle {
        x: r.x,
        y: r.y,
        width: r.width,
        height: r.height,
    };
    let blocks: Vec<_> = relations.layout.blocks.iter().map(rectangle).collect();
    let mut seen: Vec<Rectangle> = Vec::new();
    let links = relations.graph.links().iter().zip(&relations.layout.links);
    for ((link, curve), name) in links.zip(&relations.names) {
        assert_eq!(name.is_some(), !link.columns.is_empty());
        let Some(name) = name.as_ref().map(rectangle) else {
            continue;
        };
        let covered = |other: &Rectangle| other.intersects(&name);
        assert!(!blocks.iter().any(covered), "{link:?} behind a block");
        assert!(!seen.iter().any(covered), "{link:?} over another");
        let on = (0..=200).map(|i| curve.at(i as f32 / 200.0));
        let on = on.into_iter().any(|p| name.contains(Point::new(p.x, p.y)));
        assert!(on, "{link:?} is not at its line");
        seen.push(name);
    }
    seen.len()
}

/// Employee 5 is their own manager.
fn own_manager() -> Shop {
    let mut shop = mariadb();
    let names = "id|manager_id|name";
    shop.0.result.columns = columns(names);
    shop.0.result.rows = vec![cells("5|5|Grace")];
    let manager = || key("orders", "manager_id", "orders", "id");
    shop.keys("orders", "id", vec![manager()], vec![manager()]);
    shop.row("orders: id = 5", names, "5|5|Grace");
    let rows = ["5|5|Grace".into(), "6|5|Ada".into()];
    shop.list("orders: manager_id = 5", names, &rows);
    shop
}

/// Two orders of one customer, with the same two addresses.
fn two_addresses() -> Shop {
    addresses("1", "2")
}

/// The same with these billing and shipping addresses.
fn addresses(billing: &str, shipping: &str) -> Shop {
    let mut shop = mariadb();
    let order = |id| format!("{id}|222|{billing}|{shipping}");
    let names = "id|customer_id|billing_address_id|shipping_address_id";
    shop.0.result.columns = columns(names);
    shop.0.result.rows = vec![cells(&order(1044))];
    let to = |column, table| key("orders", column, table, "id");
    let keys = || {
        vec![
            to("customer_id", "customer"),
            to("billing_address_id", "address"),
            to("shipping_address_id", "address"),
        ]
    };
    let line = key("order_line", "order_id", "orders", "id");
    shop.keys("orders", "id", keys(), vec![line]);
    let note = key("note", "customer_id", "customer", "id");
    let home = key("customer", "address_id", "address", "id");
    let of_customer = vec![to("customer_id", "customer"), note];
    shop.keys("customer", "id", vec![], of_customer);
    let of_address = [keys()[1..].to_vec(), vec![home]].concat();
    shop.keys("address", "id", vec![], of_address);
    shop.row("orders: id = 1044", names, &order(1044));
    shop.row("address: id = 1", "id|street", "1|Mill Lane 4");
    shop.row("address: id = 2", "id|street", "2|Harbour 12");
    let notes: Vec<String> = (1..5).map(|i| format!("{i}|222|call {i}")).collect();
    shop.list("note: customer_id = 222", "id|customer_id|text", &notes);
    let orders = [order(1042), order(1044)];
    shop.list("orders: customer_id = 222", names, &orders);
    shop
}

#[tokio::test]
#[allow(clippy::disallowed_methods, reason = "the test's own runtime")]
async fn names_of_a_row_that_refers_to_itself_are_apart() {
    let mut desk = Desk::drawing(own_manager()).await;
    assert_eq!(check_names(&desk), 2);
    let block = desk.relations().layout.blocks[0];
    let view = desk.relations().view;
    let names = desk.relations().names.clone();
    for name in names.into_iter().flatten() {
        // They are where the drawing has them.
        let start = desk.block(|b| b.side == Side::Start);
        let x = start.x + name.x - block.x;
        let shown = desk.window.visible_all("manager_id");
        let there = |r: &Rectangle| (x..x + name.width).contains(&r.x);
        assert!(shown.iter().any(there), "{name:?}, {shown:?}, {view:?}");
    }
}

#[tokio::test]
#[allow(clippy::disallowed_methods, reason = "the test's own runtime")]
async fn name_of_a_line_behind_a_block_is_where_the_line_can_be_seen() {
    let mut desk = Desk::drawing(two_addresses()).await;
    assert_eq!(check_names(&desk), 4);
    desk.click("customer").await;
    let list = desk.list_of("orders");
    desk.press(list, Spot::Part(Part::Line(0))).await;
    // The line from the order that was opened to its addresses, which are on
    // the other side of the lists.
    let graph = &desk.relations().graph;
    let start = graph.blocks()[0].id;
    let far = graph.links().iter().filter(|l| {
        let address = |b: BlockId| graph.block(b).unwrap().table == "address";
        address(l.to.block) && l.from.block != start
    });
    assert_eq!(far.count(), 2);
    check_names(&desk);
}

/// The names of the keys in the drawing, as often as they are there.
fn key_names(desk: &Desk) -> Vec<String> {
    let relations = desk.relations();
    let links = relations.graph.links().iter().zip(&relations.names);
    let shown = links.filter(|(_, name)| name.is_some());
    let mut names: Vec<String> = shown.map(|(l, _)| l.columns.join(", ")).collect();
    names.sort();
    names
}

#[tokio::test]
#[allow(clippy::disallowed_methods, reason = "the test's own runtime")]
async fn keys_to_the_same_row_each_have_their_name() {
    let mut desk = Desk::drawing(addresses("1", "1")).await;
    assert_eq!(check_names(&desk), 4);
    let start = [
        "billing_address_id",
        "customer_id",
        "order_id",
        "shipping_address_id",
    ];
    assert_eq!(key_names(&desk), start);
    let shown = desk.window.texts();
    for start in ["billing_a", "shipping_"] {
        let name = |t: &&String| t.starts_with(start) && t.ends_with('…');
        // On the line, and as a column of the row.
        assert!(shown.iter().filter(name).count() >= 2, "{shown:?}");
    }

    // Another order with the same address, from the list of the customer. The
    // lines run behind the lists.
    desk.click("customer").await;
    let list = desk.list_of("orders");
    desk.press(list, Spot::Part(Part::Line(0))).await;
    check_names(&desk);
    let names = key_names(&desk);
    let times = |wanted: &str| names.iter().filter(|n| *n == wanted).count();
    assert_eq!(times("billing_address_id"), 2);
    assert_eq!(times("shipping_address_id"), 2);

    // And the address grown, with what else refers to it.
    desk.click("address").await;
    check_names(&desk);
}

#[tokio::test]
#[allow(clippy::disallowed_methods, reason = "the test's own runtime")]
async fn names_of_three_keys_are_apart() {
    for to_itself in [false, true] {
        let mut shop = mariadb();
        let names = "id|buyer_id|payer_id|receiver_id";
        let values = if to_itself {
            "5|5|5|5"
        } else {
            "5|222|222|222"
        };
        shop.0.result.columns = columns(names);
        shop.0.result.rows = vec![cells(values)];
        let table = if to_itself { "orders" } else { "customer" };
        let to = |column: &str| key("orders", column, table, "id");
        let keys: Vec<_> = ["buyer_id", "payer_id", "receiver_id"].map(to).into();
        let incoming = if to_itself { keys.clone() } else { vec![] };
        shop.keys("orders", "id", keys, incoming);
        shop.row("orders: id = 5", names, values);
        for column in ["buyer_id", "payer_id", "receiver_id"] {
            shop.list(&format!("orders: {column} = 5"), names, &[values.into()]);
        }
        let desk = Desk::drawing(shop).await;
        let count = if to_itself { 6 } else { 3 };
        assert_eq!(check_names(&desk), count, "to itself: {to_itself}");
    }
}

#[tokio::test]
#[allow(clippy::disallowed_methods, reason = "the test's own runtime")]
async fn names_of_three_keys_are_apart_behind_other_blocks() {
    let mut shop = mariadb();
    let names = "id|agent_id|buyer_id|payer_id|receiver_id";
    shop.0.result.columns = columns(names);
    shop.0.result.rows = vec![cells("5|7|222|222|222")];
    let to = |column, table| key("orders", column, table, "id");
    let three = ["buyer_id", "payer_id", "receiver_id"].map(|c| to(c, "customer"));
    let keys = [vec![to("agent_id", "agent")], three.to_vec()].concat();
    shop.keys("orders", "id", keys, vec![]);
    let note = key("note", "agent_id", "agent", "id");
    shop.keys("agent", "id", vec![], vec![to("agent_id", "agent"), note]);
    shop.row("orders: id = 5", names, "5|7|222|222|222");
    shop.row("agent: id = 7", "id|name", "7|Edsger");
    let notes: Vec<String> = (1..5).map(|i| format!("{i}|7|call {i}")).collect();
    shop.list("note: agent_id = 7", "id|agent_id|text", &notes);
    let orders = ["5|7|222|222|222".into(), "6|7|222|222|222".into()];
    shop.list("orders: agent_id = 7", names, &orders);
    let mut desk = Desk::drawing(shop).await;
    assert_eq!(check_names(&desk), 4);
    desk.click("agent").await;
    let list = desk.list_of("orders");
    desk.press(list, Spot::Part(Part::Line(1))).await;
    // The agent's two lists, and three keys more.
    assert_eq!(check_names(&desk), 9);
}
