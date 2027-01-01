//! Closing a tab or its connection stops an export or a copy of all rows that
//! still runs for it: with fakes, and on real servers with the variables that
//! `run_again_app` uses too; see CONTRIBUTING.md.
//!
//! A program of its own: the tests of one file share databases on the server with
//! those of no other file that runs at the same time.

mod window;

use std::io::Read;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use datadam::app::{Action, App, Clause, ClauseEdit, ConnStatus, Message};
use datadam::ui::connection_dialog::DialogMessage;
use datadam::worker::{Response, TabId};
use datadam_core::domain::export::{Format, Options};
use datadam_core::domain::{Cell, ColumnMeta, ConnId, ConnectionConfig, DriverKind, ResultSet};
use datadam_core::ports::{Connector, ExportFiles, Ports};
use datadam_core::testing::{FakeConnector, FakeDatabase, MemoryExports};
use datadam_core::usecase::export_all::ExportJob;
use datadam_infra::DiskExports;
use datadam_mysql::MySqlConnector;
use datadam_postgres::PgConnector;
use flate2::read::GzDecoder;
use iced::Task;
use iced::futures::StreamExt;
use iced::futures::stream::{BoxStream, SelectAll};
use iced::widget::text_editor::{Action as Edit, Edit as Change};
use iced_test::runtime::{Action as Effect, clipboard, task};

/// The app with all that it does in the background, which goes on while a test
/// waits for something.
struct Desk {
    app: App,
    work: SelectAll<BoxStream<'static, Effect<Message>>>,
    /// Everything that was put on the clipboard.
    copied: Vec<String>,
    conn: ConnId,
}

impl Desk {
    async fn new(ports: Ports, cfg: ConnectionConfig) -> Self {
        let conn = cfg.id;
        let mut app = window::app_with(ports);
        app.motion.enabled = false;
        app.config.upsert(cfg);
        let mut desk = Self {
            app,
            work: SelectAll::new(),
            copied: Vec::new(),
            conn,
        };
        desk.send(Message::Do(Action::Connect(conn)));
        desk.until("connected", |d| {
            matches!(d.app.conns[&d.conn].status, ConnStatus::Connected(_))
        })
        .await;
        desk
    }

    fn send(&mut self, message: Message) {
        let task = self.app.update(message);
        self.take_on(task);
    }

    fn take_on(&mut self, task: Task<Message>) {
        self.work.extend(task::into_stream(task));
    }

    /// Goes on for as long as this is not so.
    async fn until(&mut self, what: &str, done: impl Fn(&Self) -> bool) {
        let start = Instant::now();
        while !done(self) {
            assert!(start.elapsed() < Duration::from_secs(20), "never {what}");
            self.step(Duration::from_millis(20)).await;
        }
    }

    /// Goes on until nothing is left to do, or for this long.
    async fn rest(&mut self, time: Duration) {
        let start = Instant::now();
        while start.elapsed() < time && !self.work.is_empty() {
            self.step(Duration::from_millis(20)).await;
        }
    }

    async fn step(&mut self, time: Duration) {
        if self.work.is_empty() {
            tokio::time::sleep(time).await;
            return;
        }
        match tokio::time::timeout(time, self.work.next()).await {
            Ok(Some(Effect::Output(message))) => self.send(message),
            Ok(Some(Effect::Clipboard(clipboard::Action::Write { contents, .. }))) => {
                self.copied.push(contents);
            }
            _ => {}
        }
    }

    fn busy(&self, tab: TabId) -> bool {
        self.app.tab(tab).is_some_and(|t| t.kind.is_busy())
    }

    /// The titles of all notifications.
    fn told(&self) -> Vec<&str> {
        let titles = self.app.toasts.iter().map(|t| t.title.as_str());
        titles.collect()
    }

    async fn open_table(&mut self, database: &str, table: &str) -> TabId {
        self.send(Message::Do(Action::OpenData {
            conn: self.conn,
            database: database.into(),
            table: table.into(),
        }));
        let tab = self.app.active_tab.unwrap();
        self.until("loaded", |d| !d.busy(tab)).await;
        tab
    }

    async fn open_sql(&mut self, sql: &str) -> TabId {
        self.send(Message::Do(Action::OpenSql {
            conn: self.conn,
            database: None,
            sql: sql.into(),
        }));
        let tab = self.app.active_tab.unwrap();
        self.send(Message::Run { tab, script: true });
        self.until("run", |d| !d.busy(tab)).await;
        tab
    }

    /// As if the user chose this file for all rows of the tab.
    fn export_to(&mut self, tab: TabId, path: &str) {
        let query = self.app.tab(tab).unwrap().kind.query().unwrap();
        let ran = query.unread().expect("more rows");
        let job = ExportJob {
            sql: ran.sql.clone(),
            database: ran.database.clone(),
            format: Format::Csv,
            options: Options {
                header: true,
                null: "",
                table: String::new(),
                dialect: self.app.dialect(self.conn),
            },
            path: Some(path.into()),
            line_break: false,
            written: Arc::default(),
            stop: Arc::default(),
        };
        let job = Some(Box::new(job));
        self.send(Message::ExportTo { tab, job });
        assert!(self.busy(tab), "{:?}", self.told());
    }

    fn close(&mut self, how: How, tab: TabId) {
        match how {
            How::Tab => self.send(Message::Do(Action::CloseTab(tab))),
            How::Disconnect => self.send(Message::Do(Action::Disconnect(self.conn))),
            How::Delete => self.send(Message::Do(Action::DeleteConnection(self.conn))),
            How::Settings => {
                self.send(Message::Do(Action::EditConnection(self.conn)));
                self.send(Message::Dialog(DialogMessage::Host("db2".into())));
                self.send(Message::Dialog(DialogMessage::Save));
                assert!(self.app.dialog.is_none(), "it was saved");
            }
        }
    }
}

/// What closes the tab or its connection.
#[derive(Clone, Copy, Debug, PartialEq)]
enum How {
    Tab,
    Disconnect,
    Delete,
    Settings,
}
const ALL: [How; 4] = [How::Tab, How::Disconnect, How::Delete, How::Settings];

/// A server on which every query gives the first two rows of more.
async fn fake() -> (Desk, Arc<FakeDatabase>, Arc<MemoryExports>) {
    let exports = Arc::new(MemoryExports::default());
    let path = PathBuf::from("t.csv");
    exports.saved.lock().unwrap().insert(path, "old".into());
    let (desk, db) = fake_with(exports.clone()).await;
    (desk, db, exports)
}

/// The same, with exports that go here.
async fn fake_with(exports: Arc<dyn ExportFiles>) -> (Desk, Arc<FakeDatabase>) {
    let mut db = FakeDatabase::with_flavor(DriverKind::MySql);
    db.result = ResultSet {
        columns: vec![ColumnMeta {
            name: "id".into(),
            type_name: "INT".into(),
            origin: None,
        }],
        rows: vec![vec![Cell::Text("1".into())], vec![Cell::Text("2".into())]].into(),
        truncated: true,
        ..ResultSet::default()
    };
    let db = Arc::new(db);
    let ports = Ports {
        connector: Arc::new(FakeConnector::to(db.clone())),
        exports,
        ..datadam_core::testing::ports()
    };
    let mut cfg = ConnectionConfig::new(DriverKind::MySql);
    cfg.password = "secret".into();
    cfg.save_password = false;
    (Desk::new(ports, cfg).await, db)
}

fn saved(exports: &MemoryExports) -> String {
    exports.saved.lock().unwrap()[&PathBuf::from("t.csv")].clone()
}

async fn open(desk: &mut Desk, table: bool) -> TabId {
    match table {
        true => desk.open_table("shop", "orders").await,
        false => desk.open_sql("SELECT id FROM orders").await,
    }
}

#[tokio::test]
async fn closing_stops_what_still_runs() {
    for how in ALL {
        for table in [true, false] {
            for copy in [true, false] {
                let (mut desk, db, exports) = fake().await;
                let tab = open(&mut desk, table).await;
                db.reading_hangs.store(true, Ordering::SeqCst);
                match copy {
                    true => desk.send(Message::CopyResult(tab)),
                    false => desk.export_to(tab, "t.csv"),
                }
                let runs = |db: &FakeDatabase| db.executed.lock().unwrap().last().unwrap().clone();
                desk.until("reading", |_| runs(&db).starts_with("again"))
                    .await;
                desk.app.toasts.clear();

                desk.close(how, tab);
                desk.until("idle", |d| !d.busy(tab)).await;
                desk.rest(Duration::from_secs(1)).await;
                let case = format!("{how:?}, table {table}, copy {copy}");
                assert_eq!(runs(&db), "CLOSE", "{case}");
                assert!(desk.copied.is_empty(), "{case}");
                assert_eq!(saved(&exports), "old", "{case}");
                let told = desk.told();
                let stopped = if copy {
                    "Copy stopped"
                } else {
                    "Export stopped"
                };
                assert!(told.contains(&stopped), "{case}: {told:?}");
                for wrong in ["Exported", "Copied to clipboard", "failed"] {
                    assert!(!told.iter().any(|t| t.contains(wrong)), "{case}: {told:?}");
                }
                assert_eq!(desk.app.tab(tab).is_some(), {
                    how == How::Disconnect || how == How::Settings
                });
            }
        }
    }
}

/// All rows were read, but the app did not hear it yet.
/// A compressed file of all rows is whole, or it is not there.
#[tokio::test]
#[allow(
    clippy::disallowed_methods,
    reason = "looks at the files on the disk that the worker writes"
)]
async fn a_compressed_file_is_never_half() {
    let dir = std::env::temp_dir().join(format!("datadam-all-gz-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("t.csv.gz");
    let ends = ALL.map(Some).into_iter().chain([None]);
    for how in ends {
        std::fs::write(&path, "old").unwrap();
        let (mut desk, db) = fake_with(Arc::new(DiskExports)).await;
        let tab = open(&mut desk, false).await;
        db.reading_hangs.store(true, Ordering::SeqCst);
        desk.export_to(tab, path.to_str().unwrap());
        let files = || std::fs::read_dir(&dir).unwrap().count();
        desk.until("writing", |_| files() == 2).await;
        match how {
            Some(how) => desk.close(how, tab),
            None => {
                desk.send(Message::CloseRequested);
                desk.send(Message::QuitAnyway);
            }
        }
        desk.until("stopped", |_| files() == 1).await;
        desk.rest(Duration::from_secs(1)).await;
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "old", "{how:?}");
        assert_eq!(files(), 1, "{how:?}");
    }

    // And when nothing stops it, also while Datadam quits.
    for quits in [false, true] {
        std::fs::write(&path, "old").unwrap();
        let (mut desk, _) = fake_with(Arc::new(DiskExports)).await;
        let tab = open(&mut desk, false).await;
        desk.export_to(tab, path.to_str().unwrap());
        if quits {
            desk.send(Message::CloseRequested);
        }
        desk.until("exported", |d| !d.busy(tab)).await;
        let mut text = String::new();
        let packed = std::fs::read(&path).unwrap();
        let mut unpack = GzDecoder::new(&packed[..]);
        unpack.read_to_string(&mut text).unwrap();
        assert_eq!(text, "id\n1\n2\n", "{quits}");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn closing_at_the_very_end_is_told_as_it_is() {
    for how in ALL {
        for copy in [true, false] {
            let (mut desk, _, exports) = fake().await;
            let tab = open(&mut desk, true).await;
            match copy {
                true => desk.send(Message::CopyResult(tab)),
                false => desk.export_to(tab, "t.csv"),
            }
            desk.app.toasts.clear();
            // The answer, held back.
            let answer = loop {
                match desk.work.next().await.expect("an answer") {
                    Effect::Output(
                        m @ Message::Answered {
                            response: Response::Exported { .. },
                            ..
                        },
                    ) => break m,
                    Effect::Output(message) => desk.send(message),
                    _ => {}
                }
            };
            desk.close(how, tab);
            desk.send(answer);
            desk.rest(Duration::from_secs(1)).await;
            let told = desk.told();
            assert!(desk.copied.is_empty(), "{how:?}");
            if copy {
                assert!(told.contains(&"Copy stopped"), "{told:?}");
                assert!(!told.contains(&"Copied to clipboard"), "{told:?}");
                assert_eq!(saved(&exports), "old");
            } else {
                assert!(told.contains(&"Exported"), "{told:?}");
                assert!(!told.contains(&"Export stopped"), "{told:?}");
                assert_eq!(saved(&exports), "id\n1\n2\n");
            }
        }
    }
}

#[tokio::test]
async fn another_tab_or_connection_goes_on() {
    let (mut desk, db, _) = fake().await;
    let table = open(&mut desk, true).await;
    let sql = open(&mut desk, false).await;
    let idle = desk.open_sql("SELECT 2").await;
    db.reading_hangs.store(true, Ordering::SeqCst);
    desk.send(Message::CopyResult(table));
    desk.send(Message::CopyResult(sql));
    desk.app.toasts.clear();

    desk.send(Message::Do(Action::CloseTab(idle)));
    let mut other = ConnectionConfig::new(DriverKind::MySql);
    other.save_password = false;
    let id = other.id;
    desk.app.config.upsert(other);
    desk.send(Message::Do(Action::Disconnect(id)));
    desk.rest(Duration::from_millis(200)).await;
    assert!(desk.busy(table) && desk.busy(sql));

    desk.send(Message::Do(Action::CloseTab(sql)));
    desk.rest(Duration::from_millis(200)).await;
    assert!(desk.busy(table));
    let told = desk.told();
    assert_eq!(told.iter().filter(|t| t.contains("stopped")).count(), 1);
}

/// What waited for the export does not connect again by itself.
#[tokio::test]
async fn a_disconnect_stays_a_disconnect() {
    let (mut desk, db, _) = fake().await;
    let tab = open(&mut desk, true).await;
    db.reading_hangs.store(true, Ordering::SeqCst);
    desk.send(Message::CopyResult(tab));
    desk.send(Message::Do(Action::ReloadData(tab)));
    desk.send(Message::Do(Action::Disconnect(desk.conn)));
    desk.until("disconnected", |d| d.told().contains(&"Disconnected"))
        .await;
    desk.rest(Duration::from_millis(500)).await;
    let status = &desk.app.conns[&desk.conn].status;
    assert!(matches!(status, ConnStatus::Disconnected));
    let query = desk.app.tab(tab).unwrap().kind.query().unwrap();
    assert!(!query.running && query.error.is_none());
    assert_eq!(query.selected_result().unwrap().rows.len(), 2);

    // And all works again after connecting.
    db.reading_hangs.store(false, Ordering::SeqCst);
    desk.send(Message::Do(Action::Connect(desk.conn)));
    desk.until("connected", |d| {
        matches!(d.app.conns[&d.conn].status, ConnStatus::Connected(_))
    })
    .await;
    let loads = || {
        let ran = db.executed.lock().unwrap();
        ran.iter().filter(|sql| sql.contains("LIMIT")).count()
    };
    let before = loads();
    desk.send(Message::CopyResult(tab));
    desk.until("copied", |d| !d.copied.is_empty()).await;
    assert_eq!(desk.copied, ["id\n1\n2"]);
    desk.rest(Duration::from_millis(200)).await;
    assert_eq!(loads(), before, "what waited then does not come now");
}

fn servers() -> Vec<ConnectionConfig> {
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
        cfg.save_password = false;
        Some(cfg)
    };
    let mysql = config(DriverKind::MySql, "DATADAM_TEST");
    let postgres = config(DriverKind::Postgres, "DATADAM_TEST_PG");
    mysql.into_iter().chain(postgres).collect()
}

/// The first rows are there at once, and the others take the server a minute.
#[allow(clippy::disallowed_methods, reason = "a test looks at its files")]
#[tokio::test]
async fn the_server_does_not_go_on_after_closing() {
    let folder = std::env::temp_dir().join(format!("datadam-stop-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    for cfg in servers() {
        let postgres = cfg.driver == DriverKind::Postgres;
        let connector: Arc<dyn Connector> = match postgres {
            true => Arc::new(PgConnector),
            false => Arc::new(MySqlConnector),
        };
        let server = connector.connect(&cfg).await.expect("connect");
        let (kind, cascade) = match postgres {
            true => ("SCHEMA", "CASCADE"),
            false => ("DATABASE", ""),
        };
        let drop = format!("DROP {kind} IF EXISTS dd_stop {cascade}");
        let rows: Vec<String> = (1..=3000).map(|id| format!("({id})")).collect();
        let rows = rows.join(", ");
        let setup = format!(
            "{drop}; CREATE {kind} dd_stop; CREATE TABLE dd_stop.traag (id INT PRIMARY KEY);
             INSERT INTO dd_stop.traag VALUES {rows}"
        );
        server.execute(&setup, None, 1).await.expect("setup");
        let slow = "id <= 1100 OR (SELECT count(*) FROM dd_stop.traag a, dd_stop.traag b \
                    WHERE a.id + b.id > traag.id) > 0";
        let busy = match postgres {
            true => {
                "SELECT count(*) FROM pg_stat_activity WHERE query LIKE '%dd_stop.traag a%' \
                 AND state <> 'idle' AND pid <> pg_backend_pid()"
            }
            false => {
                "SELECT COUNT(*) FROM information_schema.PROCESSLIST \
                 WHERE INFO LIKE '%dd_stop.traag a%' AND ID <> CONNECTION_ID()"
            }
        };
        let count = async || {
            let sets = server.execute(busy, None, 1).await.unwrap();
            sets[0].rows.cell(0, 0).unwrap().to_clipboard()
        };
        for (how, table, copy) in [
            (How::Tab, true, true),
            (How::Tab, false, false),
            (How::Disconnect, true, false),
            (How::Disconnect, false, true),
        ] {
            let case = format!("{how:?}, table {table}, copy {copy}");
            let ports = Ports {
                connector: connector.clone(),
                exports: Arc::new(DiskExports),
                ..datadam_core::testing::ports()
            };
            let mut desk = Desk::new(ports, cfg.clone()).await;
            let tab = if table {
                let tab = desk.open_table("dd_stop", "traag").await;
                let paste = Edit::Edit(Change::Paste(Arc::new(slow.to_string())));
                desk.send(Message::Clause {
                    tab,
                    clause: Clause::Where,
                    edit: ClauseEdit::Do(paste),
                });
                desk.send(Message::Do(Action::ReloadData(tab)));
                desk.until("loaded", |d| !d.busy(tab)).await;
                tab
            } else {
                let sql = format!("SELECT id FROM dd_stop.traag WHERE {slow}");
                desk.open_sql(&sql).await
            };
            let path = folder.join("t.csv");
            std::fs::write(&path, "old").unwrap();
            match copy {
                true => desk.send(Message::CopyResult(tab)),
                false => desk.export_to(tab, path.to_str().unwrap()),
            }
            desk.rest(Duration::from_millis(700)).await;
            assert!(desk.busy(tab), "{case}: {:?}", desk.told());
            assert_eq!(count().await, "1", "{case}");

            let start = Instant::now();
            desk.close(how, tab);
            desk.until("idle", |d| !d.busy(tab)).await;
            while count().await != "0" {
                assert!(start.elapsed() < Duration::from_secs(3), "{case}: goes on");
                desk.rest(Duration::from_millis(50)).await;
            }
            desk.rest(Duration::from_secs(1)).await;
            assert!(desk.copied.is_empty(), "{case}");
            assert_eq!(std::fs::read_to_string(&path).unwrap(), "old", "{case}");
            let files = std::fs::read_dir(&folder).unwrap().count();
            assert_eq!(files, 1, "{case}: a part is left");
            assert!(desk.told().iter().any(|t| t.contains("stopped")));
        }
        server.execute(&drop, None, 1).await.unwrap();
    }
    std::fs::remove_dir_all(&folder).unwrap();
}
