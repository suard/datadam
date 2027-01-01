//! Somebody does anything at any moment in the navigator, with three connections
//! that have the same name, databases and tables, while answers come late and in
//! any order. What a click does is always about the row that is drawn there.
//!
//! The steps look random and are the same every time. For a longer run, say how
//! many walks:
//!
//! ```sh
//! DATADAM_TEST_WALKS=500 cargo test -p datadam --test random_walk
//! ```
//!
//! For one walk alone, by its number: `DATADAM_TEST_WALK=3`.
//!
//! A program of its own, so that a longer run is only this.

mod window;

use std::sync::Arc;
use std::time::{Duration, Instant};

use datadam::app::{Action, Message, Node};
use datadam::ui::icon::Icon;
use datadam::worker::Response;
use datadam_core::domain::{ConnId, ConnectionConfig, DriverKind, Schema, TableInfo, TableKind};
use datadam_core::ports::Ports;
use datadam_core::testing::{FakeConnector, FakeDatabase};
use iced::futures::StreamExt;
use iced::keyboard::key::Named;
use iced::{Event, Point, Rectangle, mouse};
use iced_test::runtime::{Action as Effect, task};
use iced_test::selector::Candidate;
use window::{Window, app_with, wait_for};

/// Each has another icon, which is how one sees them apart.
const SERVERS: [(ConnId, DriverKind, Icon); 3] = [
    (1, DriverKind::MySql, Icon::MySql),
    (2, DriverKind::MariaDb, Icon::MariaDb),
    (3, DriverKind::Postgres, Icon::Postgres),
];
const DATABASES: [&str; 5] = ["archive", "audit", "orders", "shop", "stock"];
const TABLES: [&str; 9] = [
    "address", "article", "basket", "customer", "invoice", "line", "price", "sales", "stock",
];
const ROW: f32 = 24.0;

fn host(id: ConnId) -> String {
    format!("server-{id}")
}

/// A name that only one server has, for a list that ends up at another one.
fn only_at(id: ConnId) -> String {
    format!("only_{id}")
}

/// Numbers that look random, and are the same every time.
struct Dice(u64);

impl Dice {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 20) as usize % n
    }

    fn one_of<T: Copy>(&mut self, these: &[T]) -> T {
        these[self.below(these.len())]
    }
}

/// A row of the tree as it is drawn: its icon, its name, and the part of the name
/// that is in view.
#[derive(Clone, Debug)]
struct Row {
    icon: Icon,
    name: String,
    seen: Rectangle,
}

impl Row {
    fn covers(&self, y: f32) -> bool {
        // A name is 1.3 times as high as its text, in the middle of the row.
        let around = (ROW - 14.0 * 1.3) / 2.0;
        y > self.seen.y - around && y < self.seen.y + self.seen.height + around
    }
}

struct Walk {
    window: Window,
    dice: Dice,
    /// Answers that are still on their way.
    held: Vec<Message>,
    steps: Vec<String>,
    /// Where the mouse went to on which row, and when.
    pressed: Vec<(Node, f32, Instant)>,
    /// What was checked: clicks, double clicks, menus and keys.
    checked: [usize; 4],
}

impl Walk {
    fn new(seed: u64) -> Self {
        let table = |name: String| TableInfo {
            name,
            kind: TableKind::Table,
            engine: None,
            rows_estimate: None,
            comment: String::new(),
        };
        let server = |(id, driver, _): (ConnId, DriverKind, Icon)| {
            let mut server = FakeDatabase::with_flavor(driver);
            server.echo = Some(host(id));
            let names = TABLES.map(String::from).into_iter().chain([only_at(id)]);
            let tables = names.map(table).collect();
            *server.schema.lock().unwrap() = Schema::new(tables, Vec::new(), Vec::new());
            (host(id), Arc::new(server))
        };
        let mut app = app_with(Ports {
            connector: Arc::new(FakeConnector::to_hosts(SERVERS.map(server).into())),
            ..datadam_core::testing::ports()
        });
        app.motion.enabled = false;
        for (id, driver, _) in SERVERS {
            let mut connection = ConnectionConfig::new(driver);
            connection.id = id;
            connection.name = "Shop".into();
            connection.host = host(id);
            connection.password = "secret".into();
            app.config.upsert(connection);
        }
        let mut walk = Self {
            window: Window::new(app, (1280.0, 560.0)),
            dice: Dice(seed.wrapping_mul(0x9E37_79B9_7F4A)),
            held: Vec::new(),
            steps: Vec::new(),
            pressed: Vec::new(),
            checked: [0; 4],
        };
        walk.settle();
        walk
    }

    /// Does what the app wants to have done, and draws until nothing is told any
    /// more. The servers do their work at once; what they answer waits in `held`.
    fn settle(&mut self) {
        let mut came = Vec::new();
        for _ in 0..50 {
            let told = self.window.sent.len();
            while let Some(task) = self.window.tasks.pop() {
                let Some(mut effects) = task::into_stream(task) else {
                    continue;
                };
                while let Some(effect) = wait_for(effects.next()) {
                    match effect {
                        Effect::Output(Message::Worker(answer)) => came.push(answer),
                        Effect::Output(message) => self.window.tell(message),
                        Effect::Widget(operation) => self.window.operate(operation),
                        _ => {}
                    }
                }
            }
            self.window.redraw();
            if self.window.sent.len() == told && self.window.tasks.is_empty() {
                // The app asks for several lists in any order.
                came.sort_by_cached_key(|answer| format!("{answer:?}"));
                came.into_iter().for_each(|answer| self.hold(answer));
                return;
            }
        }
        panic!("it goes on: {:?}", self.window.sent.last());
    }

    fn hold(&mut self, answer: Response) {
        let answer = match answer {
            // The fake server has none.
            Response::Databases(id, Ok(_)) => {
                let names = DATABASES.map(String::from).into_iter();
                Response::Databases(id, Ok(names.chain([only_at(id)]).collect()))
            }
            Response::Tables(id, database, Ok(_)) if self.dice.below(15) == 0 => {
                Response::Tables(id, database, Err("It went wrong".into()))
            }
            answer => answer,
        };
        self.held.push(Message::Worker(answer));
    }

    fn answer(&mut self, which: usize) {
        let answer = self.held.remove(which);
        let what = format!("{answer:?}");
        let what: String = what.chars().take(60).collect();
        self.steps.push(format!("answer {what}"));
        self.window.tell(answer);
        self.settle();
    }

    fn tell(&mut self, message: Message) {
        self.steps.push(format!("{message:?}"));
        self.window.tell(message);
        self.settle();
    }

    /// The rows of the tree, in the order in which they are drawn: a later one
    /// lies over an earlier one.
    fn rows(&mut self) -> Vec<Row> {
        let tree = self
            .window
            .select(|candidate: Candidate<'_>| match candidate {
                Candidate::Scrollable { id, bounds, .. }
                    if id == Some(&"navigator-scroll".into()) =>
                {
                    Some(bounds)
                }
                _ => None,
            })[0];
        let mut rows = Vec::new();
        let mut icon = None;
        self.window.select(|candidate: Candidate<'_>| {
            match candidate {
                Candidate::Container { id: Some(id), .. } => {
                    let kinds = [Icon::Database, Icon::Table];
                    let mut kinds = SERVERS.iter().map(|s| s.2).chain(kinds);
                    icon = kinds.find(|kind| *id == kind.id()).or(icon);
                }
                // The name comes right after its icon.
                Candidate::Text {
                    content,
                    visible_bounds,
                    ..
                } => {
                    // A row that stays at the top can stick out above the tree.
                    let seen = visible_bounds.and_then(|seen| seen.intersection(&tree));
                    if let Some((icon, seen)) = icon.take().zip(seen) {
                        let name = content.to_string();
                        rows.push(Row { icon, name, seen });
                    }
                }
                _ => {}
            }
            None
        });
        // Those that stay at the top come after all others, and the first of them
        // covers the second.
        let higher = |two: &[Row]| two[1].seen.center_y() < two[0].seen.center_y();
        if let Some(last) = rows.windows(2).position(higher) {
            rows[last + 1..].reverse();
        }
        rows
    }

    /// What one sees in the tree from the top down, and what each row stands for:
    /// a table belongs to the nearest database above it on the screen, and that to
    /// the nearest connection. The app is not asked.
    fn seen(&mut self) -> Vec<(Row, Option<Node>)> {
        let rows = self.rows();
        let on_top = |(i, row): (usize, &Row)| {
            let hidden = |over: &Row| over.covers(row.seen.center_y());
            (!rows[i + 1..].iter().any(hidden)).then(|| row.clone())
        };
        let mut seen: Vec<_> = rows.iter().enumerate().filter_map(on_top).collect();
        seen.sort_by(|a, b| a.seen.y.total_cmp(&b.seen.y));
        let (mut conn, mut database) = (None, None);
        let node = |row: Row| {
            let name = row.name.clone();
            let node = match row.icon {
                Icon::Database => {
                    database = Some(name.clone());
                    conn.map(|conn| Node::Db(conn, name))
                }
                Icon::Table => {
                    let above = conn.zip(database.clone());
                    above.map(|(conn, database)| Node::Table(conn, database, name))
                }
                icon => {
                    conn = SERVERS.iter().find(|s| s.2 == icon).map(|s| s.0);
                    database = None;
                    conn.map(Node::Conn)
                }
            };
            (row, node)
        };
        seen.into_iter().map(node).collect()
    }

    /// What is drawn at this height.
    fn node_at(&mut self, y: f32) -> Option<Node> {
        let seen = self.seen();
        seen.into_iter().find(|(row, _)| row.covers(y))?.1
    }

    /// What the last events told about a node.
    fn told_since(&self, before: usize) -> Vec<String> {
        let about = |m: &&Message| {
            matches!(
                m,
                Message::Toggle(_) | Message::Select(_) | Message::ShowMenu(_) | Message::Do(_)
            )
        };
        let told = self.window.sent[before..].iter().filter(about);
        told.map(|m| format!("{m:?}")).collect()
    }

    fn press(&mut self, button: mouse::Button) -> Vec<String> {
        let before = self.window.sent.len();
        let events = [
            mouse::Event::ButtonPressed(button),
            mouse::Event::ButtonReleased(button),
        ];
        self.window.send(events.map(Event::Mouse).to_vec());
        let told = self.told_since(before);
        self.settle();
        told
    }

    /// Goes to a row, somewhere on its name or beside it.
    fn go_to_a_row(&mut self) -> Option<(Point, Node)> {
        let seen = self.seen();
        let known: Vec<_> = seen
            .into_iter()
            .filter_map(|(row, node)| Some((row, node?)))
            .collect();
        if known.is_empty() {
            return None;
        }
        let (row, node) = known[self.dice.below(known.len())].clone();
        // Not at the same place as just before, or it is a double click.
        let mut x = 60.0 + 10.0 * self.dice.below(18) as f32;
        let quick = Duration::from_millis(400);
        self.pressed.retain(|(_, _, when)| when.elapsed() < quick);
        let pressed = |x: f32| self.pressed.iter().any(|(n, at, _)| *n == node && *at == x);
        while pressed(x) {
            x = if x > 235.0 { 60.0 } else { x + 10.0 };
        }
        self.pressed.push((node.clone(), x, Instant::now()));
        let at = Point::new(x, row.seen.center_y());
        self.window.move_to(at);
        self.settle();
        // The mouse lights up rows, but moves none.
        assert_eq!(self.node_at(at.y).as_ref(), Some(&node));
        Some((at, node))
    }

    fn click(&mut self, double: bool) {
        let Some((at, node)) = self.go_to_a_row() else {
            return;
        };
        self.steps.push(format!("click on {node:?}"));
        let start = Instant::now();
        let told = self.press(mouse::Button::Left);
        assert_eq!(told, [format!("{:?}", pressed(&node))]);
        assert_eq!(self.window.app.selected.as_ref(), Some(&node));
        self.checked[0] += 1;
        if !double {
            return;
        }
        // The first click can have moved the tree.
        let Some(now) = self.node_at(at.y) else {
            return;
        };
        self.steps.push(format!("and again, on {now:?}"));
        let told = self.press(mouse::Button::Left);
        // On a busy computer it was too late for a double click.
        let in_time = start.elapsed() < Duration::from_millis(250);
        let mut expected = vec![format!("{:?}", pressed(&now))];
        match open(&now).filter(|_| now == node) {
            Some(open) if in_time || told.len() > 1 => {
                expected.push(format!("{open:?}"));
                assert_eq!(told, expected);
                self.opened(&now);
                self.checked[1] += 1;
            }
            _ => assert_eq!(told, expected),
        }
    }

    /// The tab in view is that of this table.
    fn opened(&self, node: &Node) {
        let app = &self.window.app;
        let tab = app.tab(app.active_tab.expect("a tab")).expect("the tab");
        let (database, table) = tab.kind.table().expect("a table");
        let shown = Node::Table(tab.conn, database.into(), table.into());
        assert_eq!(&shown, node, "the tab");
    }

    fn context_menu(&mut self) {
        let Some((_, node)) = self.go_to_a_row() else {
            return;
        };
        let told = self.press(mouse::Button::Right);
        let (menu, entries) = match node.clone() {
            Node::Conn(id) => (
                datadam::app::Menu::Conn(id),
                vec![
                    ("Connect", Action::Connect(id)),
                    ("Refresh", Action::RefreshDatabases(id)),
                    ("Disconnect", Action::Disconnect(id)),
                ],
            ),
            Node::Db(id, database) => (
                datadam::app::Menu::Db(id, database.clone()),
                vec![("Refresh tables", Action::LoadTables(id, database))],
            ),
            Node::Table(conn, database, table) => (
                datadam::app::Menu::Table(conn, database.clone(), table.clone()),
                vec![
                    (
                        "View data",
                        Action::OpenData {
                            conn,
                            database: database.clone(),
                            table: table.clone(),
                        },
                    ),
                    (
                        "Structure",
                        Action::OpenStructure {
                            conn,
                            database,
                            table,
                        },
                    ),
                ],
            ),
        };
        assert_eq!(told, [format!("{:?}", Message::ShowMenu(menu))]);
        let mut there = Vec::new();
        for (label, action) in entries {
            // The menu is the last that is drawn.
            let mut last = None;
            self.window.select(|candidate: Candidate<'_>| {
                if let Candidate::Text {
                    content,
                    visible_bounds,
                    ..
                } = candidate
                    && content == label
                {
                    last = visible_bounds;
                }
                None
            });
            there.extend(last.map(|place| (label, action, place)));
        }
        assert!(!there.is_empty(), "an entry in the menu of {node:?}");
        let (label, action, place) = there.swap_remove(self.dice.below(there.len()));
        self.steps.push(format!("{label} in the menu of {node:?}"));
        self.window.move_to(place.center());
        self.settle();
        let told = self.press(mouse::Button::Left);
        assert_eq!(told, [format!("{:?}", Message::Do(action))]);
        assert!(self.window.app.menu.is_none());
        self.checked[2] += 1;
    }

    /// Down and Up go to the next row on the screen, when that can be seen.
    fn key(&mut self) {
        let keys = [
            Named::ArrowDown,
            Named::ArrowDown,
            Named::ArrowUp,
            Named::ArrowLeft,
            Named::ArrowRight,
            Named::Enter,
        ];
        let key = self.dice.one_of(&keys);
        let (seen, selected) = (self.seen(), self.window.app.selected.clone());
        // The first rows can be there only because they stay at the top.
        let free = seen.first().map_or(0.0, |(row, _)| row.seen.y + 3.0 * ROW);
        let at = seen
            .iter()
            .position(|(row, node)| selected.is_some() && *node == selected && row.seen.y > free);
        let next = match key {
            Named::ArrowDown => at.map(|i| i + 1),
            Named::ArrowUp => at.and_then(|i| i.checked_sub(1)),
            _ => None,
        };
        let next = next.and_then(|i| seen.get(i)).zip(at);
        // Not with a line in between, such as an error.
        let beside = next.filter(|((row, _), at)| {
            let apart = (row.seen.center_y() - seen[*at].0.seen.center_y()).abs();
            row.seen.y > free && apart < ROW + 2.0
        });
        let expected = beside.and_then(|((_, node), _)| node.clone());
        self.tell(Message::NavigatorKey {
            key,
            in_filter: false,
        });
        if expected.is_some() {
            assert_eq!(self.window.app.selected, expected, "after {key:?}");
            self.checked[3] += 1;
        }
    }

    fn scroll(&mut self) {
        let down = self
            .dice
            .one_of(&[-400.0, -90.0, -24.0, 13.0, 24.0, 90.0, 400.0]);
        self.steps.push(format!("scroll {down}"));
        self.window.move_to(Point::new(100.0, 300.0));
        let delta = mouse::ScrollDelta::Pixels { x: 0.0, y: -down };
        let wheel = Event::Mouse(mouse::Event::WheelScrolled { delta });
        self.window.send(vec![wheel]);
        self.settle();
    }

    fn step(&mut self) {
        match self.dice.below(20) {
            0..=4 => self.click(false),
            5 | 6 => self.click(true),
            7 | 8 => self.context_menu(),
            9 | 10 => self.key(),
            11 | 12 => self.scroll(),
            13 => {
                let text = self.dice.one_of(&["", "", "s", "st", "only", "nothing"]);
                self.tell(Message::NavigatorFilter(text.into()));
            }
            _ if self.held.is_empty() => {}
            _ => {
                let which = self.dice.below(self.held.len());
                self.answer(which);
            }
        }
        // Not ever more of them.
        let tabs = &self.window.app.tabs;
        if let Some(first) = tabs.first().filter(|_| tabs.len() > 5) {
            self.tell(Message::Do(Action::CloseTab(first.id)));
        }
        self.check();
    }

    /// What is true at any moment.
    fn check(&mut self) {
        let filter = self.window.app.nav_filter.clone();
        let seen = self.seen();
        let top = seen.first().map_or(0.0, |(row, _)| row.seen.y);
        for (row, node) in seen {
            // What a row belongs to stays in view until the last of its rows is
            // about to leave.
            let leaves = row.seen.y < top + 3.0 * ROW;
            assert!(node.is_some() || leaves, "what does {row:?} belong to?");
            let Some(Node::Conn(id) | Node::Db(id, _) | Node::Table(id, ..)) = node else {
                continue;
            };
            if row.name.starts_with("only_") {
                assert_eq!(row.name, only_at(id), "a list of another server");
            }
            if row.icon == Icon::Table {
                assert!(row.name.contains(&filter), "{} with {filter}", row.name);
            }
        }
        for tab in &self.window.app.tabs {
            let query = tab.kind.query().filter(|q| q.error.is_none());
            let Some(result) = query.and_then(|q| q.selected_result()) else {
                continue;
            };
            let cell = |column| result.rows.cell(0, column).map(|c| c.to_clipboard());
            assert_eq!(cell(0), Some(host(tab.conn)), "rows of another server");
            let (_, table) = tab.kind.table().expect("a table");
            assert!(cell(1).is_some_and(|sql| sql.contains(table)), "{table}");
        }
    }
}

fn pressed(node: &Node) -> Message {
    match node {
        Node::Table(..) => Message::Select(node.clone()),
        _ => Message::Toggle(node.clone()),
    }
}

/// What a double click on it does.
fn open(node: &Node) -> Option<Message> {
    let Node::Table(conn, database, table) = node else {
        return None;
    };
    Some(Message::Do(Action::OpenData {
        conn: *conn,
        database: database.clone(),
        table: table.clone(),
    }))
}

#[test]
fn every_click_is_about_the_row_that_is_drawn_there() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _inside = runtime.enter();
    let walks = std::env::var("DATADAM_TEST_WALKS");
    let walks = walks.map_or(8, |n| n.parse().expect("a number of walks"));
    let alone = std::env::var("DATADAM_TEST_WALK").ok();
    let alone: Option<u64> = alone.map(|n| n.parse().expect("the number of a walk"));
    let mut checked = [0; 4];
    for seed in alone.map_or(1..=walks, |n| n..=n) {
        let mut walk = Walk::new(seed);
        let all = std::panic::AssertUnwindSafe(|| {
            for _ in 0..150 {
                walk.step();
            }
            while !walk.held.is_empty() {
                walk.answer(0);
            }
            walk.check();
            let mut conns = walk.window.app.conns.values();
            assert!(!conns.any(|c| c.is_busy()), "it never ends");
        });
        if let Err(panic) = std::panic::catch_unwind(all) {
            eprintln!("walk {seed}, its steps:\n{}", walk.steps.join("\n"));
            eprintln!(
                "only this walk: DATADAM_TEST_WALK={seed} cargo test -p datadam --test random_walk"
            );
            std::panic::resume_unwind(panic);
        }
        for (all, one) in checked.iter_mut().zip(walk.checked) {
            *all += one;
        }
    }
    println!("clicks, double clicks, menus and keys: {checked:?}");
    // Double clicks depend on how fast the computer is.
    let [clicks, _, menus, keys] = checked.map(|n| n as u64);
    assert!(
        alone.is_some() || clicks > 30 * walks && menus > 5 * walks && keys > walks,
        "it saw too little: {checked:?}"
    );
}
