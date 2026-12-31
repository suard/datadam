//! Scrolling and copying ask a query again. What that must not do, with the
//! whole app on real servers: MySQL or MariaDB with `DATADAM_TEST_PORT`, and
//! PostgreSQL with `DATADAM_TEST_PG_PORT`; see the README.

mod window;

use std::sync::Arc;
use std::time::{Duration, Instant};

use datadam::app::{Action, App, Clause, ClauseEdit, DbChoice, Message, TabKind};
use datadam::ui::export_dialog::ExportMessage;
use datadam_core::domain::{ConnectionConfig, DriverKind};
use datadam_core::ports::{CHANGES_SOMETHING, Connector, Database, Ports};
use datadam_mysql::MySqlConnector;
use datadam_postgres::PgConnector;
use iced::futures::StreamExt;
use iced::widget::text_editor::{Action as Edit, Edit as Change};
use window::Window;

const ROWS: usize = 3000;

fn configs() -> Vec<ConnectionConfig> {
    let config = |driver: DriverKind, prefix: &str| {
        let var = |name: &str| std::env::var(format!("{prefix}_{name}")).ok();
        let Some(port) = var("PORT").and_then(|p| p.parse().ok()) else {
            eprintln!("{prefix}_PORT not set — test skipped");
            return None;
        };
        let mut cfg = ConnectionConfig::new(driver);
        cfg.host = var("HOST").unwrap_or_else(|| "127.0.0.1".into());
        cfg.port = port;
        cfg.user = var("USER").unwrap_or_else(|| driver.default_user().into());
        cfg.password = var("PASSWORD").unwrap_or_default();
        cfg.database = var("DATABASE");
        cfg.save_password = false;
        Some(cfg)
    };
    let mysql = config(DriverKind::MySql, "DATADAM_TEST");
    let postgres = config(DriverKind::Postgres, "DATADAM_TEST_PG");
    mysql.into_iter().chain(postgres).collect()
}

struct Live {
    window: Window,
    tab: u64,
    /// Another connection to the server, for the test itself.
    server: Arc<dyn Database>,
    postgres: bool,
    name: String,
}

impl Live {
    /// An SQL tab with no database chosen, but a typed one: `name`, with 3,000
    /// rows of `eigen` in `groot_…`. Where the settings lead there is a table
    /// of that name too, with those of `ander`.
    async fn new(mut cfg: ConnectionConfig, name: &str) -> Self {
        let postgres = cfg.driver == DriverKind::Postgres;
        let connector: Arc<dyn Connector> = match postgres {
            true => Arc::new(PgConnector),
            false => Arc::new(MySqlConnector),
        };
        let server = connector.connect(&cfg).await.expect("connect");
        let name = format!("dd_{name}");
        let (kind, home) = match postgres {
            true => ("SCHEMA", "public".to_string()),
            false => ("DATABASE", format!("{name}_home")),
        };
        let cascade = if postgres { "CASCADE" } else { "" };
        let mut setup = format!("DROP {kind} IF EXISTS {name} {cascade}; CREATE {kind} {name};");
        if postgres {
            setup += &format!("DROP TABLE IF EXISTS {home}.groot_{name};");
        } else {
            setup += &format!("DROP DATABASE IF EXISTS {home}; CREATE DATABASE {home};");
            cfg.database = Some(home.clone());
        }
        for (place, who) in [(&name, "eigen"), (&home, "ander")] {
            let rows: Vec<String> = (1..=ROWS).map(|id| format!("({id}, '{who}')")).collect();
            setup += &format!(
                "CREATE TABLE {place}.groot_{name} (id INT PRIMARY KEY, wie VARCHAR(20));
                 INSERT INTO {place}.groot_{name} VALUES {};",
                rows.join(", ")
            );
        }
        setup += &format!(
            "CREATE TABLE {name}.klant (id INT PRIMARY KEY, naam VARCHAR(20));
             INSERT INTO {name}.klant VALUES (1, 'oud'); CREATE TABLE {name}.log (id INT);"
        );
        server.execute(&setup, None, 1).await.expect("setup");
        let writes = if postgres {
            format!(
                "CREATE FUNCTION {name}.schrijf(x int) RETURNS int LANGUAGE plpgsql AS \
                 $$ BEGIN INSERT INTO {name}.log VALUES (x); RETURN x; END $$"
            )
        } else {
            format!(
                "CREATE FUNCTION {name}.schrijf(x INT) RETURNS INT DETERMINISTIC \
                 MODIFIES SQL DATA BEGIN INSERT INTO {name}.log VALUES (x); RETURN x; END"
            )
        };
        let view = format!(
            "CREATE VIEW {name}.kijk AS SELECT {name}.schrijf(id) AS id FROM {name}.groot_{name}"
        );
        for sql in [&writes, &view] {
            server.execute(sql, None, 1).await.expect("setup");
        }

        let conn = cfg.id;
        let mut app = App::new(Ports {
            connector,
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
            postgres,
            name,
        };
        // The tab begins with the one from the settings.
        let none = Message::SetDatabase(tab, DbChoice(None));
        live.window.update(none).await;
        let go = if postgres {
            format!("SET search_path TO {}", live.name)
        } else {
            format!("USE {}", live.name)
        };
        live.run(&go).await;
        live
    }

    async fn run(&mut self, sql: &str) {
        let tab = self.tab;
        let paste = Edit::Edit(Change::Paste(Arc::new(sql.to_string())));
        for edit in [Edit::SelectAll, paste] {
            self.window.update(Message::Editor(tab, edit)).await;
        }
        let run = Message::Run { tab, script: true };
        self.window.update(run).await;
        assert!(!self.window.app.tab(tab).unwrap().kind.is_busy());
    }

    /// Scrolls near the end of what is loaded.
    async fn scroll(&mut self) {
        let tab = self.tab;
        let app = &mut self.window.app;
        let Some(TabKind::Sql(s)) = app
            .tabs
            .iter_mut()
            .find(|t| t.id == tab)
            .map(|t| &mut t.kind)
        else {
            panic!("no SQL tab");
        };
        s.query.scroll.y = 900.0 * 24.0;
        s.query.scroll.height = 300.0;
        // What the first one asks for goes out with the next.
        for _ in 0..2 {
            self.window.update(Message::Frame(Instant::now())).await;
        }
    }

    async fn write(&mut self, clause: Clause, text: &str) {
        let paste = Edit::Edit(Change::Paste(Arc::new(text.to_string())));
        let text = if text.is_empty() {
            Edit::Edit(Change::Delete)
        } else {
            paste
        };
        for action in [Edit::SelectAll, text] {
            let edit = ClauseEdit::Do(action);
            let tab = self.tab;
            self.window
                .update(Message::Clause { tab, clause, edit })
                .await;
        }
    }

    async fn copy_all(&mut self) {
        self.window.update(Message::OpenExport(self.tab)).await;
        let copy = Message::Export(ExportMessage::Copy);
        self.window.update(copy).await;
    }

    fn loaded(&self) -> usize {
        let tab = self.window.app.tab(self.tab).unwrap();
        let shown = tab.kind.query().unwrap().selected_result();
        shown.map_or(0, |rs| rs.rows.len())
    }

    /// The last notification.
    fn told(&self) -> (&str, &str) {
        let toast = self.window.app.toasts.last().expect("a notification");
        (&toast.title, &toast.body)
    }

    async fn number(&self, sql: &str) -> String {
        let sql = sql.replace("{}", &self.name);
        let sets = self.server.execute(&sql, None, 1).await.unwrap();
        sets[0].rows[0][0].to_clipboard()
    }

    /// The server ends the session with this number.
    async fn kill(&self, id: String) {
        let (kill, left) = if self.postgres {
            (
                format!("SELECT pg_terminate_backend({id})"),
                format!("SELECT count(*) FROM pg_stat_activity WHERE pid = {id}"),
            )
        } else {
            (
                format!("KILL {id}"),
                format!("SELECT COUNT(*) FROM information_schema.PROCESSLIST WHERE ID = {id}"),
            )
        };
        self.server.execute(&kill, None, 1).await.unwrap();
        for _ in 0..50 {
            if self.number(&left).await == "0" {
                return;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("the session is still there");
    }

    async fn clean_up(self) {
        let name = &self.name;
        let sql = match self.postgres {
            true => format!("DROP SCHEMA {name} CASCADE; DROP TABLE public.groot_{name}"),
            false => format!("DROP DATABASE {name}; DROP DATABASE {name}_home"),
        };
        self.server.execute(&sql, None, 1).await.unwrap();
    }
}

#[tokio::test]
async fn more_rows_come_while_scrolling() {
    for cfg in configs() {
        let mut s = Live::new(cfg, "meer").await;
        s.run("SELECT id, upper(wie) FROM groot_dd_meer ORDER BY id")
            .await;
        assert_eq!(s.loaded(), 1000);
        assert!(s.window.shows("First 1,000 row(s) · scroll for more"));
        s.scroll().await;
        assert_eq!(s.loaded(), ROWS);
        s.clean_up().await;
    }
}

/// The division by zero is past the first rows. In PostgreSQL it would end the
/// transaction, and the change with it.
#[tokio::test]
async fn an_open_transaction_is_left_alone() {
    for cfg in configs() {
        let mut s = Live::new(cfg, "open").await;
        s.run("UPDATE klant SET naam = 'belangrijk' WHERE id = 1")
            .await;
        s.run("SELECT id, 1 / (2500 - id) AS deel FROM groot_dd_open ORDER BY id")
            .await;
        assert_eq!(s.loaded(), 1000);
        let bar = "First 1,000 row(s) · commit or roll back to load more";
        assert!(s.window.shows(bar));
        s.scroll().await;
        s.copy_all().await;
        assert_eq!(s.loaded(), 1000);
        s.window.app.export_dialog = None;

        let end = Message::EndTransaction {
            tab: s.tab,
            commit: true,
        };
        s.window.update(end).await;
        assert_eq!(s.told().0, "Committed");
        assert_eq!(s.number("SELECT naam FROM {}.klant").await, "belangrijk");
        // Now it does, and what goes wrong is no harm.
        s.scroll().await;
        match s.postgres {
            true => assert_eq!(s.told(), ("Could not load more rows", "division by zero")),
            false => assert_eq!(s.loaded(), ROWS),
        }
        assert_eq!(s.number("SELECT naam FROM {}.klant").await, "belangrijk");
        s.clean_up().await;
    }
}

/// On a new session the same name is another table.
#[tokio::test]
async fn a_closed_session_gives_no_rows_of_another_table() {
    for cfg in configs() {
        for copy in [false, true] {
            let mut s = Live::new(cfg.clone(), "dicht").await;
            // In the first rows, so that the session is known.
            let id = match s.postgres {
                true => "pg_backend_pid()",
                false => "CONNECTION_ID()",
            };
            s.run(&format!(
                "SELECT id, wie, {id} FROM groot_dd_dicht ORDER BY id"
            ))
            .await;
            assert_eq!(s.loaded(), 1000);
            let tab = s.window.app.tab(s.tab).unwrap();
            let shown = tab.kind.query().unwrap().selected_result().unwrap();
            assert_eq!(shown.rows[0][1].to_clipboard(), "eigen");
            let session = shown.rows[0][2].to_clipboard();
            s.kill(session).await;

            let title = if copy {
                s.copy_all().await;
                "Copy failed"
            } else {
                s.scroll().await;
                "Could not load more rows"
            };
            let (told, why) = s.told();
            assert_eq!(told, title);
            assert!(why.contains("session") && why.contains("closed"), "{why}");
            assert_eq!(s.loaded(), 1000);
            // The next copy has what is loaded, and says why.
            s.copy_all().await;
            let (told, why) = s.told();
            assert_eq!(told, "Copied to clipboard");
            assert!(
                why.contains("the session they came from was closed"),
                "{why}"
            );
            s.clean_up().await;
        }
    }
}

#[tokio::test]
async fn a_function_that_writes_does_so_once() {
    for cfg in configs() {
        let mut s = Live::new(cfg, "eens").await;
        let logged = "SELECT count(*) FROM {}.log";
        s.run("SELECT schrijf(id) FROM groot_dd_eens ORDER BY id")
            .await;
        assert_eq!(s.loaded(), ROWS);
        assert!(!s.window.app.about_more(s.tab).contains("scroll"));
        s.scroll().await;
        assert_eq!(s.loaded(), ROWS);
        assert_eq!(s.number(logged).await, ROWS.to_string());

        // A view hides it: then the server says no.
        s.run("SELECT id FROM kijk").await;
        assert_eq!(s.loaded(), 1000);
        let before = s.number(logged).await;
        s.copy_all().await;
        assert_eq!(s.told(), ("Copy failed", CHANGES_SOMETHING));
        // It is not tried again, not by scrolling either.
        s.copy_all().await;
        let (told, why) = s.told();
        assert_eq!(told, "Copied to clipboard");
        assert!(why.contains("the query changes something"), "{why}");
        assert!(!s.window.app.about_more(s.tab).contains("scroll"));
        s.scroll().await;
        assert_eq!((s.loaded(), s.number(logged).await), (1000, before));
        s.run("SELECT id FROM kijk").await;
        let before = s.number(logged).await;
        s.scroll().await;
        assert_eq!(s.told(), ("Could not load more rows", CHANGES_SOMETHING));
        assert_eq!((s.loaded(), s.number(logged).await), (1000, before));
        assert!(s.window.shows("First 1,000 row(s)"));
        // The session can write again.
        s.run("SELECT schrijf(1)").await;
        assert_eq!(s.loaded(), 1);
        s.clean_up().await;
    }
}

/// The data viewer shows a limited number of rows, its export has them all.
#[tokio::test]
async fn an_export_of_a_table_has_more_than_its_limit() {
    for cfg in configs() {
        let mut s = Live::new(cfg, "tabel").await;
        let conn = s.window.app.tab(s.tab).unwrap().conn;
        let open = Action::OpenData {
            conn,
            database: s.name.clone(),
            table: format!("groot_{}", s.name),
        };
        s.window.update(Message::Do(open)).await;
        s.tab = s.window.app.active_tab.unwrap();
        s.write(Clause::Where, "id > 1000").await;
        let load = Message::Do(Action::ReloadData(s.tab));
        s.window.update(load).await;
        assert_eq!(s.loaded(), 200);
        s.copy_all().await;
        let (title, body) = s.told();
        assert_eq!(title, "Copied to clipboard");
        assert!(body.starts_with("2,000 row(s)"), "{body}");
        assert_eq!(s.loaded(), 200, "the screen stays as it was");

        // After a comment the limit is on the next line.
        let mut fields = vec![
            ("id > 1000 -- laatste deel", "", "2,000"),
            ("", "id DESC -- nieuwste eerst", "3,000"),
            ("id > 500 -- deel", "id -- eerst", "2,500"),
        ];
        if !s.postgres {
            fields.push(("id > 1000 # deel", "", "2,000"));
        }
        for (filter, order_by, rows) in fields {
            s.write(Clause::Where, filter).await;
            s.write(Clause::OrderBy, order_by).await;
            let load = Message::Do(Action::ReloadData(s.tab));
            s.window.update(load).await;
            assert_eq!(s.loaded(), 200, "{filter} {order_by}");
            s.copy_all().await;
            let (title, body) = s.told();
            assert_eq!(title, "Copied to clipboard", "{body}");
            assert!(body.starts_with(&format!("{rows} row(s)")), "{body}");
        }
        s.clean_up().await;
    }
}

/// The user closes the tab or the connection while a change runs. What is said
/// about it afterwards is what the server has.
#[tokio::test]
async fn what_is_told_about_a_change_that_ends_late_is_true() {
    for cfg in configs() {
        for (close_tab, manual) in [(true, false), (false, false), (true, true), (false, true)] {
            let mut s = Live::new(cfg.clone(), "laat").await;
            let (tab, conn) = (s.tab, cfg.id);
            if !manual {
                s.window.update(Message::ToggleCommitMode(tab)).await;
            }
            let slow = match s.postgres {
                true => "pg_sleep(0.7)::text = ''",
                false => "SLEEP(0.7) = 0",
            };
            let sql = format!("UPDATE klant SET naam = 'nieuw' WHERE id = 1 AND {slow}");
            let paste = Edit::Edit(Change::Paste(Arc::new(sql)));
            for edit in [Edit::SelectAll, paste] {
                s.window.update(Message::Editor(tab, edit)).await;
            }
            let run = Message::Run { tab, script: true };
            let running = s.window.app.update(run);
            let mut effects = iced_test::runtime::task::into_stream(running).unwrap();
            let answers = tokio::spawn(async move {
                let mut answers = Vec::new();
                while let Some(effect) = effects.next().await {
                    if let iced_test::runtime::Action::Output(message) = effect {
                        answers.push(message);
                    }
                }
                answers
            });
            tokio::time::sleep(Duration::from_millis(200)).await;

            let close = match close_tab {
                true => Action::CloseTab(tab),
                false => Action::Disconnect(conn),
            };
            s.window.update(Message::Do(close)).await;
            assert_eq!(s.window.app.confirm_discard.is_some(), manual);
            if manual {
                s.window.update(Message::ConfirmDiscard).await;
            }
            if !close_tab {
                // No connection comes, so the run is given up.
                let right = s.window.app.config.get(conn).unwrap().clone();
                let mut wrong = right.clone();
                wrong.port = 1;
                s.window.app.config.upsert(wrong);
                s.window.update(Message::Do(Action::Connect(conn))).await;
                s.window.app.config.upsert(right);
            }
            s.window.app.toasts.clear();
            for answer in answers.await.unwrap() {
                s.window.update(answer).await;
            }
            let (title, body) = s.told();
            assert!(title.starts_with("An earlier run"), "{title}: {body}");
            let has = s.number("SELECT naam FROM {}.klant WHERE id = 1").await;
            match title {
                "An earlier run was done" => assert_eq!(has, "nieuw", "{body}"),
                "An earlier run was rolled back" => assert_eq!(has, "oud", "{body}"),
                _ if body.contains("Nothing of it") => assert_eq!(has, "oud", "{body}"),
                _ => assert!(body.contains("look on the server"), "{body}"),
            }
            s.clean_up().await;
        }
    }
}
