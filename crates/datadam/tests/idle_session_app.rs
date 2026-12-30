//! A SQL tab whose session the server ended while nobody used it: the whole
//! app on a real MySQL or MariaDB server. Skipped without `DATADAM_TEST_PORT`;
//! see the README.

mod window;

use std::sync::Arc;
use std::time::Duration;

use datadam::app::{Action, DbChoice, Message};
use datadam_core::domain::{ConnectionConfig, ConnectionMode, DriverKind};
use datadam_core::ports::{Connector, Database, Ports};
use datadam_mysql::MySqlConnector;
use iced::widget::text_editor::{Action as Edit, Edit as Change};
use window::{Window, app_with};

const DELETE: &str = "DELETE FROM klant WHERE id = 12";

fn config() -> Option<ConnectionConfig> {
    let port = std::env::var("DATADAM_TEST_PORT").ok()?.parse().ok()?;
    let mut cfg = ConnectionConfig::new(DriverKind::MySql);
    cfg.name = "Bob-db".into();
    cfg.host = std::env::var("DATADAM_TEST_HOST").unwrap_or_else(|_| "127.0.0.1".into());
    cfg.port = port;
    cfg.user = std::env::var("DATADAM_TEST_USER").unwrap_or_else(|_| "root".into());
    cfg.password = std::env::var("DATADAM_TEST_PASSWORD").unwrap_or_default();
    cfg.save_password = false;
    Some(cfg)
}

/// How the server ends a session.
#[derive(Clone, Copy, Debug)]
enum End {
    Kill,
    IdleTooLong,
}

struct Live {
    window: Window,
    tab: u64,
    /// Another connection to the server, for the test itself.
    server: Arc<dyn Database>,
    /// The database in the settings, and the other one.
    shop: String,
    prod: String,
}

impl Live {
    /// An SQL tab with "(none)" chosen. Both databases have a table `klant`
    /// with the row 12. `name` keeps tests that run together apart.
    async fn new(name: &str, mode: ConnectionMode) -> Option<Self> {
        let Some(mut cfg) = config() else {
            eprintln!("DATADAM_TEST_PORT not set — test skipped");
            return None;
        };
        cfg.mode = mode;
        let server = MySqlConnector.connect(&cfg).await.expect("connect");
        let shop = format!("datadam_{name}_shop");
        let prod = format!("datadam_{name}_prod");
        for database in [&shop, &prod] {
            let setup = format!(
                "DROP DATABASE IF EXISTS {database}; CREATE DATABASE {database};
                 CREATE TABLE {database}.klant (id INT PRIMARY KEY);
                 INSERT INTO {database}.klant VALUES (12)"
            );
            server.execute(&setup, None, 1).await.expect("setup");
        }
        cfg.database = Some(shop.clone());
        let conn = cfg.id;
        let mut app = app_with(Ports {
            connector: Arc::new(MySqlConnector),
            ..datadam_core::testing::ports()
        });
        app.motion.enabled = false;
        app.config.upsert(cfg);
        let mut window = Window::new(app, (1280.0, 800.0));
        let open = Action::OpenSql {
            conn,
            database: None,
            sql: String::new(),
        };
        window.update(Message::Do(open)).await;
        let tab = window.app.active_tab.unwrap();
        let mut live = Self {
            window,
            tab,
            server,
            shop,
            prod,
        };
        live.choose(None).await;
        Some(live)
    }

    async fn choose(&mut self, database: Option<String>) {
        let choose = Message::SetDatabase(self.tab, DbChoice(database));
        self.window.update(choose).await;
    }

    /// Runs `sql`, and says yes to a question.
    async fn run(&mut self, sql: &str) {
        let tab = self.tab;
        let paste = Edit::Edit(Change::Paste(Arc::new(sql.to_string())));
        for edit in [Edit::SelectAll, paste] {
            self.window.update(Message::Editor(tab, edit)).await;
        }
        let run = Message::Run { tab, script: true };
        self.window.update(run).await;
        if self.window.app.confirm_run.is_some() {
            self.window.update(Message::ConfirmRun).await;
        }
        assert!(!self.window.app.tab(tab).unwrap().kind.is_busy());
    }

    /// Commits what is open.
    async fn commit(&mut self) {
        let end = Message::EndTransaction {
            tab: self.tab,
            commit: true,
        };
        self.window.update(end).await;
    }

    fn error(&self) -> Option<String> {
        let tab = self.window.app.tab(self.tab).unwrap();
        tab.kind.query().unwrap().error_text().map(Into::into)
    }

    async fn number(&self, sql: &str) -> Option<String> {
        let sets = self.server.execute(sql, None, 1).await.unwrap();
        sets[0].rows.first().map(|row| row[0].to_clipboard())
    }

    /// How many rows there are, for a connection that sees what is committed.
    async fn rows(&self, database: &str) -> String {
        let count = format!("SELECT COUNT(*) FROM {database}.klant");
        self.number(&count).await.unwrap()
    }

    /// The server ends the session of the tab, which is in `database`.
    async fn end(&mut self, end: End, database: &str) {
        let find = format!("SELECT ID FROM information_schema.PROCESSLIST WHERE DB = '{database}'");
        if let End::IdleTooLong = end {
            self.run("SET SESSION wait_timeout = 1").await;
        }
        let id = self.number(&find).await.expect("the session of the tab");
        if let End::Kill = end {
            let kill = format!("KILL {id}");
            self.server.execute(&kill, None, 1).await.unwrap();
        }
        for _ in 0..50 {
            if self.number(&find).await.is_none() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("the session is still there");
    }

    /// Whether the bar has this database.
    fn bar_has(&self, database: &str) -> bool {
        self.window.shows(&format!("› {database}"))
    }

    async fn clean_up(self) {
        for database in [&self.shop, &self.prod] {
            let drop = format!("DROP DATABASE {database}");
            self.server.execute(&drop, None, 1).await.unwrap();
        }
    }
}

/// The delete must not go to the database from the settings, while the bar and
/// the question named the other one.
async fn runs_nothing_in_another_database(end: End) {
    let name = format!("{end:?}").to_lowercase();
    for mode in [ConnectionMode::Normal, ConnectionMode::Cautious] {
        for typed in [true, false] {
            let what = format!("{end:?}, {mode:?}, typed: {typed}");
            let Some(mut s) = Live::new(&name, mode).await else {
                return;
            };
            let (shop, prod) = (s.shop.clone(), s.prod.clone());
            if typed {
                s.run(&format!("USE {prod}")).await;
            } else {
                s.choose(Some(prod.clone())).await;
                s.run("SELECT 1").await;
                s.choose(None).await;
            }
            assert!(s.bar_has(&prod), "{what}");
            s.end(end, &prod).await;

            s.run(DELETE).await;
            let told = format!(
                "The server closed this tab's session, so it is back in {shop}. \
                 Nothing was run; run it again."
            );
            assert_eq!(s.error(), Some(told), "{what}");
            assert_eq!(
                (s.rows(&shop).await, s.rows(&prod).await),
                ("1".into(), "1".into())
            );
            assert!(s.bar_has(&shop) && !s.bar_has(&prod), "{what}");

            // Now the bar says where it goes.
            s.run(DELETE).await;
            assert_eq!(s.error(), None, "{what}");
            s.commit().await;
            assert_eq!(
                (s.rows(&shop).await, s.rows(&prod).await),
                ("0".into(), "1".into())
            );
            s.clean_up().await;
        }
    }
}

#[tokio::test]
#[allow(clippy::disallowed_methods, reason = "the test's own runtime")]
async fn a_killed_session_runs_nothing_in_another_database() {
    runs_nothing_in_another_database(End::Kill).await;
}

#[tokio::test]
#[allow(clippy::disallowed_methods, reason = "the test's own runtime")]
async fn a_session_that_was_idle_too_long_runs_nothing_in_another_database() {
    runs_nothing_in_another_database(End::IdleTooLong).await;
}

/// It goes to the same place as before: nobody has to hear about it.
#[tokio::test]
#[allow(clippy::disallowed_methods, reason = "the test's own runtime")]
async fn a_new_session_in_the_same_database_goes_on() {
    for end in [End::Kill, End::IdleTooLong] {
        for chosen in [false, true] {
            let Some(mut s) = Live::new("same", ConnectionMode::Normal).await else {
                return;
            };
            let (shop, prod) = (s.shop.clone(), s.prod.clone());
            if chosen {
                s.choose(Some(prod.clone())).await;
            }
            s.run("SELECT 1").await;
            let (here, other) = if chosen {
                (&prod, &shop)
            } else {
                (&shop, &prod)
            };
            s.end(end, here).await;
            s.run(DELETE).await;
            assert_eq!(s.error(), None, "{end:?}, chosen: {chosen}");
            s.commit().await;
            assert_eq!(
                (s.rows(here).await, s.rows(other).await),
                ("0".into(), "1".into())
            );
            s.clean_up().await;
        }
    }
}
