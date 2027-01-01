//! What Datadam says about a change when the connection breaks before the answer
//! is there, with the whole app on real servers behind a proxy: MySQL or MariaDB
//! with `DATADAM_TEST_PORT`, and PostgreSQL with `DATADAM_TEST_PG_PORT`; see
//! CONTRIBUTING.md.
//!
//! A program of its own, as it has to be run against each server.

mod server;
mod window;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use datadam::app::{Action, Message};
use datadam::ui::row_editor::{RowEditorMessage, Status};
use datadam_core::domain::{ConnectionConfig, DriverKind};
use datadam_core::ports::{Connector, Database, Ports};
use datadam_mysql::MySqlConnector;
use datadam_postgres::PgConnector;
use iced::futures::StreamExt;
use iced::widget::text_editor::{Action as Edit, Edit as Change};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};
use tokio::task::AbortHandle;
use window::Window;

fn configs() -> Vec<ConnectionConfig> {
    let mysql = server::config(DriverKind::MySql, Arc::new(MySqlConnector));
    let postgres = server::config(DriverKind::Postgres, Arc::new(PgConnector));
    mysql.into_iter().chain(postgres).collect()
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Breaks {
    /// The server gets it and answers, but the answer does not arrive.
    AfterTheChange,
    /// The server never gets it.
    BeforeTheChange,
    /// The server ends the session while a procedure goes on after its COMMIT.
    Killed,
    /// The server gets it, and nothing arrives any more: the user disconnects.
    Silent,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Side {
    App,
    Server,
}

/// What one side says. The name of a database has the digits of its run in it, so a
/// value has to come with what is around it.
struct At(Side, Vec<u8>);

/// Lies between the app and the server. When `at` comes by, the connection
/// breaks.
#[derive(Clone)]
struct Proxy {
    at: Arc<Mutex<Option<At>>>,
    /// Where it broke and what the server answered, to read after a failure.
    story: Arc<Mutex<Vec<String>>>,
    carrying: Arc<Mutex<Vec<AbortHandle>>>,
    breaks: Breaks,
    /// The server answered what was cut off.
    answered: Arc<AtomicBool>,
}

impl Proxy {
    /// Its port, and what sets when it breaks.
    async fn before(server: String, breaks: Breaks) -> (u16, Self) {
        let proxy = Self {
            at: Arc::default(),
            story: Arc::default(),
            carrying: Arc::default(),
            breaks,
            answered: Arc::default(),
        };
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let this = proxy.clone();
        tokio::spawn(async move {
            while let Ok((app, _)) = listener.accept().await {
                let server = TcpStream::connect(&server).await.unwrap();
                let carrying = tokio::spawn(this.clone().carry(app, server));
                this.carrying.lock().unwrap().push(carrying.abort_handle());
            }
        });
        (port, proxy)
    }

    fn is_it(&self, side: Side, bytes: &[u8]) -> bool {
        let found = |At(_, at): &At| bytes.windows(at.len()).position(|w| w == at);
        let is_it = |at: &mut At| at.0 == side && found(at).is_some();
        let Some(at) = self.at.lock().unwrap().take_if(is_it) else {
            return false;
        };
        let (place, text) = (found(&at).unwrap(), at.1.escape_ascii());
        self.tell(format!("it broke at \"{text}\", byte {place} of:"));
        self.hear(side, bytes);
        true
    }

    fn tell(&self, line: String) {
        self.story.lock().unwrap().push(line);
    }

    fn hear(&self, side: Side, bytes: &[u8]) {
        let start = bytes[..bytes.len().min(300)].escape_ascii();
        self.tell(format!("{side:?}, {} bytes: \"{start}\"", bytes.len()));
    }

    async fn carry(self, app: TcpStream, server: TcpStream) {
        let (mut from_app, mut to_app) = app.into_split();
        let (mut from_server, mut to_server) = server.into_split();
        let (mut sent, mut said) = (vec![0; 65536], vec![0; 65536]);
        let mut broken = false;
        loop {
            tokio::select! {
                read = from_app.read(&mut sent) => {
                    let Ok(n @ 1..) = read else { return };
                    broken |= self.is_it(Side::App, &sent[..n]);
                    if broken && self.breaks == Breaks::BeforeTheChange {
                        return;
                    }
                    if to_server.write_all(&sent[..n]).await.is_err() {
                        return;
                    }
                }
                read = from_server.read(&mut said) => {
                    let Ok(n @ 1..) = read else { return };
                    if broken {
                        self.hear(Side::Server, &said[..n]);
                    }
                    broken |= self.is_it(Side::Server, &said[..n]);
                    if broken {
                        self.answered.store(true, Ordering::SeqCst);
                        if self.breaks == Breaks::Silent {
                            continue;
                        }
                        return;
                    }
                    if to_app.write_all(&said[..n]).await.is_err() {
                        return;
                    }
                }
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Does {
    Saves,
    Adds,
    Deletes,
    Commits,
    /// Each statement is committed at once.
    Inserts,
    Updates,
    Calls,
    /// A procedure that commits, in Manual.
    CallsInManual,
    /// A change in Manual, which nobody commits.
    InsertsInManual,
    Reads,
}

/// Passes on what comes of a task while the test does something else.
fn follow(task: iced::Task<Message>, heard: UnboundedSender<Message>) {
    let Some(mut effects) = iced_test::runtime::task::into_stream(task) else {
        return;
    };
    tokio::spawn(async move {
        while let Some(effect) = effects.next().await {
            if let iced_test::runtime::Action::Output(message) = effect {
                let _ = heard.send(message);
            }
        }
    });
}

struct Live {
    window: Window,
    server: Arc<dyn Database>,
    at: ConnectionConfig,
    postgres: bool,
    name: String,
    conn: u64,
    proxy: Proxy,
}

impl Live {
    async fn new(mut cfg: ConnectionConfig, breaks: Breaks, name: String) -> Self {
        let postgres = cfg.driver == DriverKind::Postgres;
        let connector: Arc<dyn Connector> = match postgres {
            true => Arc::new(PgConnector),
            false => Arc::new(MySqlConnector),
        };
        let server = connector.connect(&cfg).await.expect("connect");
        let at = cfg.clone();
        if postgres {
            let schema = format!("CREATE SCHEMA {name}");
            server.execute(&schema, None, 1).await.expect("setup");
        } else {
            server::create(&cfg, &[&name]).await;
        }
        let setup = format!(
            "CREATE TABLE {name}.klant (id INT PRIMARY KEY, naam VARCHAR(20));
             INSERT INTO {name}.klant VALUES (7001, 'oud')"
        );
        server.execute(&setup, None, 1).await.expect("setup");
        let procedure = match postgres {
            true => format!(
                "CREATE PROCEDURE {name}.p() LANGUAGE plpgsql AS $$ BEGIN \
                 INSERT INTO {name}.klant VALUES (7002, 'nieuw'); COMMIT; END $$"
            ),
            false => format!(
                "CREATE PROCEDURE {name}.p() BEGIN \
                 INSERT INTO {name}.klant VALUES (7002, 'nieuw'); COMMIT; END"
            ),
        };
        let sleep = match (breaks, postgres) {
            (Breaks::Killed, true) => "COMMIT; PERFORM pg_sleep(9);",
            (Breaks::Killed, false) => "COMMIT; DO SLEEP(IF('{name};' = '', 0, 9));",
            _ => "COMMIT;",
        };
        // The name is for finding it in the list of what runs.
        let procedure = procedure.replace("COMMIT;", &sleep.replace("{name}", &name));
        server.execute(&procedure, None, 1).await.expect("setup");

        let address = format!("{}:{}", cfg.host, cfg.port);
        let (port, proxy) = Proxy::before(address, breaks).await;
        (cfg.host, cfg.port) = ("127.0.0.1".into(), port);
        let conn = cfg.id;
        let mut app = window::app_with(Ports {
            connector,
            ..datadam_core::testing::ports()
        });
        app.motion.enabled = false;
        app.config.upsert(cfg);
        Self {
            window: Window::new(app, (1280.0, 800.0)),
            server,
            at,
            postgres,
            name,
            conn,
            proxy,
        }
    }

    async fn open(&mut self, action: Action) -> u64 {
        self.window.update(Message::Do(action)).await;
        self.window.app.active_tab.unwrap()
    }

    async fn write(&mut self, tab: u64, sql: &str) {
        let paste = Edit::Edit(Change::Paste(Arc::new(sql.to_string())));
        for edit in [Edit::SelectAll, paste] {
            self.window.update(Message::Editor(tab, edit)).await;
        }
    }

    /// Does this until the connection breaks at it.
    async fn does(&mut self, does: Does) -> u64 {
        let run = |tab| Message::Run { tab, script: true };
        let is_row = matches!(does, Does::Saves | Does::Adds | Does::Deletes);
        let (tab, last, at) = if is_row {
            let tab = self
                .open(Action::OpenData {
                    conn: self.conn,
                    database: self.name.clone(),
                    table: "klant".into(),
                })
                .await;
            let edit = match does {
                Does::Saves => Action::EditRow(tab, 0),
                Does::Adds => Action::AddRow(tab),
                _ => Action::DeleteRow(tab, 0),
            };
            self.window.update(Message::Do(edit)).await;
            let mut fields = Vec::new();
            if does == Does::Adds {
                fields.push((0, "7002"));
            }
            if does != Does::Deletes {
                fields.push((1, "nieuw"));
            }
            for (i, value) in fields {
                let typed = RowEditorMessage::Line(i, value.into());
                self.window.update(Message::RowEditor(typed)).await;
            }
            let last = match does {
                Does::Deletes => Message::ConfirmDelete,
                _ => Message::RowEditor(RowEditorMessage::Save),
            };
            // For MySQL a value, with its length before it: that is how it comes with
            // the EXECUTE, when the statement is there already.
            let at: &[u8] = match (self.postgres, does) {
                (true, _) => b"COMMIT",
                (false, Does::Deletes) => b"\x047001",
                (false, _) => b"\x05nieuw",
            };
            (tab, last, At(Side::App, at.into()))
        } else {
            let tab = self
                .open(Action::OpenSql {
                    conn: self.conn,
                    database: None,
                    sql: String::new(),
                })
                .await;
            if !matches!(
                does,
                Does::Commits | Does::CallsInManual | Does::InsertsInManual
            ) {
                self.window.update(Message::ToggleCommitMode(tab)).await;
            }
            let name = self.name.clone();
            // PostgreSQL gets the SQL twice: first to look at it. This is what it
            // says when it is done.
            let after = self.postgres && self.proxy.breaks != Breaks::BeforeTheChange;
            let sql = match does {
                Does::Calls | Does::CallsInManual => format!("CALL {name}.p()"),
                Does::Updates => format!("UPDATE {name}.klant SET naam = 'nieuw' WHERE id = 7001"),
                Does::Reads => format!("SELECT * FROM {name}.klant WHERE id = 7001"),
                _ => format!("INSERT INTO {name}.klant VALUES (7002, 'nieuw')"),
            };
            self.write(tab, &sql).await;
            let app = |text: &str| At(Side::App, text.into());
            let server = |text: &str| At(Side::Server, text.into());
            match does {
                Does::Commits => {
                    self.window.update(run(tab)).await;
                    let commit = true;
                    (tab, Message::EndTransaction { tab, commit }, app("COMMIT"))
                }
                Does::Inserts if after => (tab, run(tab), server("INSERT 0 1\0")),
                Does::Updates if after => (tab, run(tab), server("UPDATE 1\0")),
                Does::Calls if after => (tab, run(tab), server("CALL\0")),
                _ => (tab, run(tab), app(&sql)),
            }
        };
        self.window.app.toasts.clear();
        self.window.app.log.clear();
        *self.proxy.at.lock().unwrap() = Some(at);
        if self.proxy.breaks == Breaks::Killed {
            *self.proxy.at.lock().unwrap() = None;
            let server = self.server.clone();
            let (kill, running) = (self.kill(), self.running());
            let killing = tokio::spawn(async move {
                for _ in 0..200 {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    let sets = server.execute(&running, None, 1).await.unwrap();
                    if let Some(id) = sets[0].rows.cell(0, 0) {
                        // It sleeps, so the COMMIT is done.
                        tokio::time::sleep(Duration::from_millis(300)).await;
                        let kill = kill.replace("{}", &id.to_clipboard());
                        server.execute(&kill, None, 1).await.unwrap();
                        return;
                    }
                }
                panic!("it does not run");
            });
            self.window.update(last).await;
            killing.await.unwrap();
        } else if self.proxy.breaks == Breaks::Silent {
            self.disconnects_during(last).await;
        } else {
            self.window.update(last).await;
        }
        if self.proxy.at.lock().unwrap().is_some() {
            self.window.app.log.push("nothing broke: failed".into());
        }
        tab
    }

    fn kill(&self) -> String {
        match self.postgres {
            true => "SELECT pg_terminate_backend({})".into(),
            false => "KILL {}".into(),
        }
    }

    /// Gives the session that runs the procedure.
    fn running(&self) -> String {
        // In parts, so that this does not find itself.
        let (start, end) = self.name.split_at(5);
        match self.postgres {
            true => format!(
                "SELECT pid FROM pg_stat_activity WHERE state = 'active' \
                 AND query LIKE 'CALL ' || '{start}' || '{end}.p()%'"
            ),
            false => format!(
                "SELECT ID FROM information_schema.PROCESSLIST WHERE STATE = 'User sleep' \
                 AND INFO LIKE CONCAT('%', '{start}', '{end}', ';%')"
            ),
        }
    }

    async fn disconnects_during(&mut self, last: Message) {
        let (heard, mut answers) = unbounded_channel();
        follow(self.window.app.update(last), heard.clone());
        // The app looks at the SQL first, apart from the window: what comes of that
        // has to arrive before anything is sent.
        for _ in 0..500 {
            if self.proxy.answered.load(Ordering::SeqCst) {
                break;
            }
            let next = tokio::time::timeout(Duration::from_millis(20), answers.recv());
            if let Ok(Some(message)) = next.await {
                follow(self.window.app.update(message), heard.clone());
            }
        }
        drop(heard);
        assert!(
            self.proxy.answered.load(Ordering::SeqCst),
            "{} {:?} {:?}",
            self.name,
            self.window.app.log,
            self.proxy.story.lock().unwrap()
        );
        let leave = Message::Do(Action::Disconnect(self.conn));
        self.window.update(leave).await;
        if self.window.app.confirm_discard.is_some() {
            self.window.update(Message::ConfirmDiscard).await;
        }
        // It may take a while, or for ever.
        let until = tokio::time::Instant::now() + Duration::from_secs(4);
        while let Ok(Some(late)) = tokio::time::timeout_at(until, answers.recv()).await {
            self.window.update(late).await;
        }
    }

    /// Whether the change is there.
    async fn is_done(&self, does: Does) -> bool {
        let filter = match does {
            Does::Saves | Does::Updates => "id = 7001 AND naam = 'nieuw'",
            Does::Deletes => "id = 7001",
            _ => "id = 7002",
        };
        let sql = format!("SELECT count(*) FROM {}.klant WHERE {filter}", self.name);
        let sets = self.server.execute(&sql, None, 1).await.unwrap();
        let found = sets[0].rows.cell(0, 0).unwrap().to_clipboard() == "1";
        found != (does == Does::Deletes)
    }

    async fn clean_up(self) {
        // What is still open keeps the table.
        for carrying in self.proxy.carrying.lock().unwrap().drain(..) {
            carrying.abort();
        }
        if !self.postgres {
            return server::remove(&self.at, &[&self.name]).await;
        }
        let sql = format!("DROP SCHEMA {} CASCADE", self.name);
        self.server.execute(&sql, None, 1).await.unwrap();
    }
}

#[tokio::test]
async fn a_change_whose_answer_never_came_is_not_said_to_have_failed() {
    use Does::*;
    let mut wrong = Vec::new();
    // Not all of them at once: a server takes about a hundred connections.
    for breaks in [
        Breaks::AfterTheChange,
        Breaks::BeforeTheChange,
        Breaks::Silent,
        Breaks::Killed,
    ] {
        let calls = [Calls, CallsInManual];
        let others = [
            Saves,
            Adds,
            Deletes,
            Commits,
            Inserts,
            Updates,
            InsertsInManual,
            Reads,
        ];
        let others = others.iter().filter(|_| breaks != Breaks::Killed);
        let does = calls.iter().chain(others);
        let cases = configs()
            .into_iter()
            .flat_map(|cfg| does.clone().map(move |does| (cfg.clone(), *does)));
        // PostgreSQL refuses the COMMIT in it at once: there is nothing to end.
        let ends_at_once = |cfg: &ConnectionConfig, does| {
            (breaks, does) == (Breaks::Killed, CallsInManual) && cfg.driver == DriverKind::Postgres
        };
        let cases = cases.filter(|(cfg, does)| !ends_at_once(cfg, *does));
        let cases = cases.map(|(cfg, does)| async move {
            let driver = cfg.driver;
            let case = a_change_without_an_answer(cfg, breaks, does);
            let ended = tokio::time::timeout(Duration::from_secs(40), case).await;
            ended.unwrap_or_else(|_| Some(format!("{driver:?} {breaks:?} {does:?} hangs")))
        });
        wrong.extend(iced::futures::future::join_all(cases).await);
    }
    let wrong: Vec<String> = wrong.into_iter().flatten().collect();
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
}

/// What is wrong with what it says, if anything is.
async fn a_change_without_an_answer(
    cfg: ConnectionConfig,
    breaks: Breaks,
    does: Does,
) -> Option<String> {
    // The number of a run can have any digits in it, also those of a value below.
    let name = format!("datadam_7001_{breaks:?}_{does:?}").to_lowercase();
    let name = server::own(&name).to_string();
    let mut s = Live::new(cfg, breaks, name).await;
    let tab = s.does(does).await;
    let done = s.is_done(does).await;
    let app = &s.window.app;
    let mut said: Vec<String> = app
        .toasts
        .iter()
        .map(|t| format!("{}: {}", t.title, t.body))
        .collect();
    said.extend(app.log.iter().cloned());
    if let Some(editor) = &app.row_editor {
        assert_eq!(editor.tab, tab);
        match &editor.status {
            Status::Failed(e) => said.push(format!("editor: {e}")),
            _ => said.push("editor: Saving failed to end".into()),
        }
    }
    let tells = |t: &String| t.contains("failed") || t.contains("not known");
    said.extend(s.window.texts().into_iter().filter(tells));
    let what = format!(
        "{} {breaks:?} {does:?}, done: {done}\n    {}\n    {}",
        if s.postgres { "PostgreSQL" } else { "MySQL" },
        s.proxy.story.lock().unwrap().join("\n    "),
        said.join("\n    ")
    );
    let all = said.join("\n");
    let unknown = all.contains("not known");
    // PostgreSQL refuses a COMMIT in a transaction of Datadam.
    let certain = matches!(does, InsertsInManual | Reads) || does == CallsInManual && s.postgres;
    use Does::*;
    let right = if certain {
        !done && !unknown
    } else {
        // The server did it, when it got it.
        let expected = breaks != Breaks::BeforeTheChange;
        let wrong = ["failed", "Failed", "rolled back", "nothing of it"];
        done == expected && unknown && !wrong.iter().any(|w| all.contains(w))
    };
    let kept = match does {
        Saves | Adds => s.window.app.row_editor.is_some(),
        _ => true,
    };
    s.clean_up().await;
    (!right || !kept).then_some(what)
}
