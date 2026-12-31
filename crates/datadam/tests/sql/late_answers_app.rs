//! An answer only counts for the question it belongs to. Two servers answer
//! late and out of order, while the user disconnects, connects again, and
//! changes the host.

mod window;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::Ordering;

use datadam::app::{Action, App, Clause, ClauseEdit, ConnStatus, Load, Message, TabKind};
use datadam::ui::connection_dialog::DialogMessage;
use datadam::ui::row_editor::{RowEditorMessage, Status};
use datadam::worker::{EditError, Response, TabId};
use datadam_core::domain::{
    ColumnInfo, ConnId, ConnectionConfig, Dialect, DriverKind, IndexInfo, TableStructure,
};
use datadam_core::error::DbError;
use datadam_core::ports::Ports;
use datadam_core::testing::{FakeConnector, FakeDatabase, failure_of, script};
use iced::Task;
use iced::futures::StreamExt;
use iced::widget::text_editor::{self, Edit};
use iced_test::runtime::{Action as Effect, task};

/// The hosts that answer. Any other one refuses.
const HOSTS: [&str; 3] = ["first", "second", "third"];

struct Late {
    app: App,
    servers: HashMap<String, Arc<FakeDatabase>>,
    conn: ConnId,
    /// Answers that are still on their way, the oldest first.
    held: Vec<Message>,
    /// All notifications so far: the app itself forgets them.
    told: Vec<String>,
    seen: HashSet<u64>,
}

impl Late {
    async fn new() -> Self {
        let databases: HashMap<String, _> = HOSTS
            .map(|host| {
                let mut database = FakeDatabase::default();
                database.echo = Some(host.into());
                *database.structure.lock().unwrap() = structure();
                (host.to_string(), Arc::new(database))
            })
            .into();
        let mut app = window::app_with(Ports {
            connector: Arc::new(FakeConnector::to_hosts(databases.clone())),
            ..datadam_core::testing::ports()
        });
        app.motion.enabled = false;
        let mut c = ConnectionConfig::new(DriverKind::MariaDb);
        c.name = "Shop".into();
        c.host = HOSTS[0].into();
        c.password = "secret".into();
        let conn = c.id;
        app.config.upsert(c);
        Self {
            app,
            servers: databases,
            conn,
            held: Vec::new(),
            told: Vec::new(),
            seen: HashSet::new(),
        }
    }

    /// The server does its work at once; what it answers waits in `held`.
    async fn send(&mut self, message: Message) {
        let task = self.app.update(message);
        self.work(task).await;
        for toast in &self.app.toasts {
            if self.seen.insert(toast.id) {
                self.told.push(format!("{}: {}", toast.title, toast.body));
            }
        }
    }

    async fn work(&mut self, task: Task<Message>) {
        let Some(mut effects) = task::into_stream(task) else {
            return;
        };
        while let Some(effect) = effects.next().await {
            match effect {
                // Read on this computer, before the server hears of it.
                Effect::Output(message @ Message::Worker(Response::Analysed { .. })) => {
                    let task = self.app.update(message);
                    Box::pin(self.work(task)).await;
                }
                Effect::Output(message) => self.held.push(message),
                _ => {}
            }
        }
    }

    /// Everything that is on its way comes in, in order.
    async fn answer_all(&mut self) {
        while !self.held.is_empty() {
            let next = self.held.remove(0);
            self.send(next).await;
        }
    }

    /// The answers that are on their way now come later than all others.
    fn keep(&mut self) -> Vec<Message> {
        std::mem::take(&mut self.held)
    }

    async fn deliver(&mut self, late: Vec<Message>) {
        for message in late {
            self.send(message).await;
        }
    }

    async fn open_table(&mut self) -> TabId {
        self.send(Message::Do(Action::OpenData {
            conn: self.conn,
            database: "shop".into(),
            table: "item".into(),
        }))
        .await;
        self.app.active_tab.unwrap()
    }

    async fn open_sql(&mut self, sql: &str) -> TabId {
        self.send(Message::Do(Action::OpenSql {
            conn: self.conn,
            database: None,
            sql: sql.into(),
        }))
        .await;
        self.app.active_tab.unwrap()
    }

    async fn write_sql(&mut self, tab: TabId, sql: &str) {
        for action in write(sql) {
            self.send(Message::Editor(tab, action)).await;
        }
    }

    async fn run(&mut self, tab: TabId, sql: &str) {
        self.write_sql(tab, sql).await;
        self.send(Message::Run { tab, script: true }).await;
    }

    async fn filter(&mut self, tab: TabId, text: &str) {
        for action in write(text) {
            self.send(Message::Clause {
                tab,
                clause: Clause::Where,
                edit: ClauseEdit::Do(action),
            })
            .await;
        }
    }

    async fn load(&mut self, tab: TabId) {
        self.send(Message::Do(Action::ReloadData(tab))).await;
    }

    async fn disconnect(&mut self) {
        self.send(Message::Do(Action::Disconnect(self.conn))).await;
        self.agree().await;
    }

    /// To what would roll back an open transaction.
    async fn agree(&mut self) {
        if self.app.confirm_discard.is_some() {
            self.send(Message::ConfirmDiscard).await;
        }
    }

    async fn host(&mut self, host: &str) {
        for message in [
            Message::Do(Action::EditConnection(self.conn)),
            Message::Dialog(DialogMessage::Host(host.into())),
            Message::Dialog(DialogMessage::Save),
        ] {
            self.send(message).await;
        }
        self.agree().await;
    }

    async fn connect(&mut self) {
        self.send(Message::Do(Action::Connect(self.conn))).await;
    }

    /// Disconnects and fails to connect again, so all that ran is given up.
    async fn give_up(&mut self) {
        let before = self.app.config.get(self.conn).unwrap().host.clone();
        self.disconnect().await;
        self.answer_all().await;
        self.host("nowhere").await;
        self.connect().await;
        self.answer_all().await;
        let status = &self.app.conns[&self.conn].status;
        assert!(matches!(status, ConnStatus::Failed(_)));
        self.host(&before).await;
        self.answer_all().await;
    }

    fn host_now(&self) -> &str {
        &self.app.config.get(self.conn).unwrap().host
    }

    fn busy(&self, tab: TabId) -> bool {
        self.app.tab(tab).is_some_and(|t| t.kind.is_busy())
    }

    /// The server and the SQL of the rows in view, when there are any.
    fn in_view(&self, tab: TabId) -> Option<(String, String)> {
        let q = self.app.tab(tab)?.kind.query()?;
        let q = Some(q).filter(|q| q.shows_rows() && q.error.is_none())?;
        let rows = &q.selected_result()?.rows;
        let cell = |col| Some(rows.cell(0, col)?.to_clipboard());
        Some((cell(0)?, cell(1)?))
    }

    fn error(&self, tab: TabId) -> Option<&str> {
        self.app.tab(tab)?.kind.query()?.error_text()
    }

    /// The notifications with this in them.
    fn told(&self, what: &str) -> Vec<&String> {
        self.told.iter().filter(|t| t.contains(what)).collect()
    }
}

fn structure() -> TableStructure {
    let column = |name: &str| ColumnInfo {
        name: name.into(),
        column_type: "text".into(),
        nullable: false,
        key: if name == "sql" { "PRI" } else { "" }.into(),
        default: None,
        extra: String::new(),
        comment: String::new(),
    };
    TableStructure {
        columns: vec![column("server"), column("sql")],
        indexes: vec![IndexInfo {
            name: "PRIMARY".into(),
            columns: vec!["sql".into()],
            unique: true,
            primary: true,
            index_type: "BTREE".into(),
        }],
        ddl: String::new(),
    }
}

fn write(text: &str) -> [text_editor::Action; 2] {
    let edit = match text {
        "" => Edit::Delete,
        _ => Edit::Paste(Arc::new(text.into())),
    };
    [
        text_editor::Action::SelectAll,
        text_editor::Action::Edit(edit),
    ]
}

fn row(host: &str, sql: &str) -> Option<(String, String)> {
    Some((host.into(), sql.into()))
}

const ALL: &str = "SELECT * FROM shop.item LIMIT 200";
const NEW: &str = "SELECT * FROM shop.item WHERE id = 2 LIMIT 200";

/// Of the same server with another filter, and of another server.
#[tokio::test]
async fn an_answer_to_a_load_that_was_given_up_shows_nothing() {
    for (host, older) in [
        ("first", "id = 1"),
        ("second", "id = 1"),
        ("second", "no_such = 1"),
        ("first", "no_such = 1"),
        ("second", "id = 2"),
    ] {
        let mut l = Late::new().await;
        let tab = l.open_table().await;
        l.answer_all().await;
        assert_eq!(l.in_view(tab), row("first", ALL));
        l.filter(tab, older).await;
        l.load(tab).await;
        let late = l.keep();
        l.give_up().await;
        let noted = |l: &Late| l.app.data_tab(tab).unwrap().from_before().is_some();
        assert!(!l.busy(tab) && noted(&l));

        if host == "second" {
            l.host(host).await;
        }
        l.filter(tab, "id = 2").await;
        l.load(tab).await;
        // The connection comes, the rows do not yet.
        let connected = l.held.remove(0);
        l.send(connected).await;
        let newer = l.keep();
        l.deliver(late).await;
        assert!(l.busy(tab), "{host} {older}: the newer one still runs");
        assert_eq!(l.in_view(tab), row("first", ALL), "{host} {older}");
        assert!(noted(&l), "{host} {older}");

        l.deliver(newer).await;
        l.answer_all().await;
        assert!(!l.busy(tab));
        assert_eq!(l.in_view(tab), row(host, NEW));
        assert!(!l.app.rows_outdated(tab));
    }
}

/// Also when the newer one was there first, or nothing was asked since.
#[tokio::test]
async fn a_late_answer_does_not_replace_what_is_in_view() {
    for (sql, again) in [(false, false), (false, true), (true, false), (true, true)] {
        let mut l = Late::new().await;
        let tab = match sql {
            true => l.open_sql("SELECT 0").await,
            false => l.open_table().await,
        };
        l.answer_all().await;
        if sql {
            l.run(tab, "SELECT 1").await;
        } else {
            l.filter(tab, "id = 1").await;
            l.load(tab).await;
        }
        let late = l.keep();
        l.give_up().await;
        let shown = |l: &Late| (l.error(tab).map(String::from), l.in_view(tab));
        let before = shown(&l);
        assert_eq!(before.0.is_some(), sql);
        assert_eq!(before.1.is_some(), !sql);
        if again {
            l.host("second").await;
            if sql {
                l.run(tab, "SELECT 2").await;
            } else {
                l.filter(tab, "id = 2").await;
                l.load(tab).await;
            }
            l.answer_all().await;
        }
        l.deliver(late).await;
        l.answer_all().await;
        assert!(!l.busy(tab));
        if again {
            let expected = if sql { "SELECT 2" } else { NEW };
            assert_eq!(l.in_view(tab), row("second", expected));
        } else {
            assert_eq!(shown(&l), before);
        }
    }
}

/// An SQL tab on a connection that is there, with nothing on its way.
async fn sql_tab(auto: bool) -> (Late, TabId) {
    let mut l = Late::new().await;
    l.connect().await;
    l.answer_all().await;
    let tab = l.open_sql("SELECT 0").await;
    if auto {
        l.send(Message::ToggleCommitMode(tab)).await;
    }
    l.answer_all().await;
    (l, tab)
}

/// The user must be able to know whether it was done.
#[tokio::test]
async fn a_late_answer_to_a_write_is_told() {
    let plain = "UPDATE a SET b = 1 WHERE c = 1";
    let (ended, back, failed) = (
        "An earlier run ended",
        "An earlier run was rolled back",
        "An earlier run failed",
    );
    let (unsure, not_committed) = ("look on the server", "was not committed");
    for (auto, sql, title, says) in [
        // The server can have autocommit off.
        (true, plain, ended, unsure),
        (false, plain, back, not_committed),
        (
            false,
            "UPDATE a SET b = 1 WHERE c = 1; COMMIT",
            ended,
            unsure,
        ),
        // It can commit.
        (false, "CALL p(1)", ended, unsure),
        (true, "CALL no_such(1)", failed, unsure),
        (true, "UPDATE a SET b = 1 WHERE no_such = 1", failed, unsure),
        (
            false,
            "UPDATE a SET b = 1 WHERE no_such = 1",
            failed,
            not_committed,
        ),
        (true, "SELECT schrijf(1)", ended, unsure),
    ] {
        for closed in [false, true] {
            let (mut l, tab) = sql_tab(auto).await;
            l.run(tab, sql).await;
            let late = l.keep();
            if closed {
                l.send(Message::Do(Action::CloseTab(tab))).await;
                l.agree().await;
                assert!(l.app.tab(tab).is_none());
            } else {
                l.give_up().await;
                l.run(tab, "SELECT 2").await;
            }
            l.deliver(late).await;
            let told = l.told(title);
            assert_eq!(told.len(), 1, "{sql} {closed}: {:?}", l.told);
            assert!(
                [sql, "Shop", says].iter().all(|w| told[0].contains(w)),
                "{told:?}"
            );
            let logged = l.app.log.iter().filter(|line| line.contains(title));
            assert_eq!(logged.count(), 1, "{sql} {closed}");
            l.answer_all().await;
            if !closed {
                assert_eq!(l.in_view(tab), row("first", "SELECT 2"));
            }
        }
    }
    // What only reads is no news.
    let (mut l, tab) = sql_tab(true).await;
    l.run(tab, "SELECT 1").await;
    let late = l.keep();
    l.give_up().await;
    let before = l.told.len();
    l.deliver(late).await;
    assert_eq!(l.told.len(), before, "{:?}", l.told);
}

/// The user agreed to a Disconnect. The tab is free at once.
#[tokio::test]
async fn a_disconnect_ends_the_wait_for_every_run() {
    let update = "UPDATE a SET b = 1 WHERE c = 1";
    for (auto, before, sql, title) in [
        (false, None, update, "An earlier run was rolled back: "),
        (
            false,
            Some(update),
            update,
            "An earlier run was rolled back: ",
        ),
        (true, None, update, "An earlier run ended: "),
        (true, None, "CALL no_such(1)", "An earlier run failed: "),
        (false, Some(update), "SELECT 1", ""),
    ] {
        for newer in [false, true] {
            let (mut l, tab) = sql_tab(auto).await;
            if let Some(before) = before {
                l.run(tab, before).await;
                l.answer_all().await;
            }
            l.run(tab, sql).await;
            let late = l.keep();
            l.disconnect().await;
            assert!(!l.busy(tab), "{sql}");
            assert!(!l.app.conns[&l.conn].is_connected());
            if newer {
                l.connect().await;
                l.answer_all().await;
                l.run(tab, "UPDATE a SET b = 2 WHERE c = 2").await;
                assert!(l.busy(tab));
            }
            l.told.clear();
            l.deliver(late).await;
            assert_eq!(l.busy(tab), newer, "{sql}");
            assert_eq!(l.told.len(), usize::from(!title.is_empty()), "{:?}", l.told);
            assert!(l.told.iter().all(|t| t.starts_with(title)), "{:?}", l.told);
            l.answer_all().await;
            if newer {
                let second = row("first", "UPDATE a SET b = 2 WHERE c = 2");
                assert_eq!(l.in_view(tab), second);
                assert_eq!(l.told("Done: ").len(), 1);
            }
        }
    }
}

/// Rows stay in view then, and say from when they are. So it is for the rows
/// that are being copied.
#[tokio::test]
async fn rows_keep_their_note_after_a_disconnect() {
    for copies in [false, true] {
        let (mut l, tab) = table_with_key().await;
        let before = l.in_view(tab);
        assert!(before.is_some());
        if copies {
            l.send(Message::CopyResult(tab)).await;
        } else {
            l.filter(tab, "id = 2").await;
            l.load(tab).await;
        }
        assert!(l.busy(tab));
        let late = l.keep();
        l.disconnect().await;
        let noted = |l: &Late| l.app.data_tab(tab).unwrap().from_before().is_some();
        for late in [vec![], late] {
            l.deliver(late).await;
            assert!(!l.busy(tab));
            assert_eq!(l.in_view(tab), before);
            assert_eq!(noted(&l), !copies);
        }
    }
}

/// Closing takes a while on the first server, and the user goes on to the
/// second and the third one. Nothing of the first says anything about those.
#[tokio::test]
async fn a_late_end_of_an_older_connection_leaves_the_newer_one_alone() {
    let (mut l, tab) = sql_tab(false).await;
    l.run(tab, "SELECT 1").await;
    l.answer_all().await;
    l.servers["first"].close_hangs.store(true, Ordering::SeqCst);
    let closing = l.app.update(Message::Do(Action::Disconnect(l.conn)));
    let mut closing = task::into_stream(closing).unwrap();

    // In the meantime.
    for (host, sql) in [
        ("second", "UPDATE a SET b = 1 WHERE id = 1"),
        ("third", "UPDATE a SET b = 1 WHERE id = 2"),
    ] {
        l.host(host).await;
        l.connect().await;
        l.answer_all().await;
        l.run(tab, sql).await;
        l.answer_all().await;
        assert_eq!(l.in_view(tab), row(host, sql));
        if host == "second" {
            while let Some(effect) = closing.next().await {
                if let Effect::Output(message) = effect {
                    l.send(message).await;
                }
            }
            assert!(l.app.conns[&l.conn].is_connected());
            let TabKind::Sql(s) = &l.app.tab(tab).unwrap().kind else {
                panic!("no SQL tab");
            };
            assert!(s.tx.open);
        }
    }
    let did = |host: &str| l.servers[host].executed.lock().unwrap().join("; ");
    assert!(!did("second").contains("id = 2"), "{}", did("second"));
    assert!(did("third").contains("id = 2"), "{}", did("third"));
}

/// The server can have done it before it was gone.
#[tokio::test]
async fn a_late_save_without_an_answer_of_the_server_is_not_certain() {
    for (error, certain) in [
        (EditError::Unknown("gone".into()), false),
        (EditError::Failed("no such value".into()), true),
    ] {
        for given_up in [false, true] {
            let (mut l, tab) = table_with_key().await;
            l.send(Message::Do(Action::AddRow(tab))).await;
            l.send(Message::RowEditor(RowEditorMessage::Line(0, "new".into())))
                .await;
            l.send(Message::RowEditor(RowEditorMessage::Save)).await;
            let mut late = l.keep();
            let Some(Message::Answered {
                response: Response::EditDone { result, .. },
                ..
            }) = late.first_mut()
            else {
                panic!("another answer");
            };
            *result = Err(error.clone());
            if given_up {
                l.give_up().await;
            } else {
                l.disconnect().await;
            }
            l.deliver(late).await;
            let title = |certain| {
                if certain {
                    "Saving failed"
                } else {
                    "Maybe not saved"
                }
            };
            let said = l.told(title(certain));
            assert_eq!(said.len(), 1, "{:?}", l.told);
            assert_eq!(!said[0].contains("not known"), certain, "{said:?}");
            assert!(l.told(title(!certain)).is_empty(), "{:?}", l.told);
        }
    }
}

/// The answer comes late, and is only that the connection is gone.
#[tokio::test]
async fn a_late_end_without_an_answer_of_the_server_is_not_a_failure() {
    let update = "UPDATE a SET b = 1 WHERE c = 1";
    for (auto, commits, title) in [
        (true, false, "Maybe not done"),
        // That one was in a transaction.
        (false, false, "An earlier run failed"),
        (false, true, "Maybe not committed"),
    ] {
        let (mut l, tab) = sql_tab(auto).await;
        l.run(tab, update).await;
        if commits {
            l.answer_all().await;
            l.send(Message::EndTransaction { tab, commit: true }).await;
        }
        let mut late = l.keep();
        let Some(Message::Answered { response, .. }) = late.first_mut() else {
            panic!("another answer");
        };
        match response {
            Response::QueryDone { result, .. } => {
                let gone = DbError::Unreachable("gone".into());
                *result = Err(failure_of(&script(Dialect::MySql, update), gone));
            }
            Response::TransactionEnded { result, .. } => {
                *result = Err(EditError::Unknown("gone".into()));
            }
            other => panic!("another answer: {other:?}"),
        }
        l.disconnect().await;
        l.told.clear();
        l.deliver(late).await;
        assert_eq!(l.told.len(), 1, "{:?}", l.told);
        assert!(l.told[0].starts_with(title), "{:?}", l.told);
        assert_eq!(l.told[0].contains("was not committed"), !auto && !commits);
    }
}

/// The user disconnects while the server works. It may never answer, so what is not
/// known is said at once.
#[tokio::test]
async fn a_disconnect_says_what_is_not_known() {
    // In the row editor, which keeps what was typed.
    let (mut l, tab) = table_with_key().await;
    l.send(Message::Do(Action::AddRow(tab))).await;
    l.send(Message::RowEditor(RowEditorMessage::Line(0, "new".into())))
        .await;
    l.send(Message::RowEditor(RowEditorMessage::Save)).await;
    l.disconnect().await;
    let editor = l.app.row_editor.as_ref().expect("the editor");
    let Status::Failed(text) = &editor.status else {
        panic!("still saving");
    };
    assert!(
        text.contains("not known whether the row was saved"),
        "{text}"
    );

    // One that was not sent yet is known.
    l.send(Message::RowEditor(RowEditorMessage::Save)).await;
    l.disconnect().await;
    let editor = l.app.row_editor.as_ref().expect("the editor");
    let Status::Failed(text) = &editor.status else {
        panic!("still saving");
    };
    assert!(!text.contains("not known"), "{text}");

    let (mut l, tab) = table_with_key().await;
    l.send(Message::Do(Action::DeleteRow(tab, 0))).await;
    l.send(Message::ConfirmDelete).await;
    l.disconnect().await;
    assert!(l.app.deleting.is_none());
    assert_eq!(l.told("Maybe not deleted").len(), 1, "{:?}", l.told);

    let (mut l, tab) = sql_tab(false).await;
    l.run(tab, "UPDATE a SET b = 1 WHERE c = 1").await;
    l.answer_all().await;
    let commit = true;
    l.send(Message::EndTransaction { tab, commit }).await;
    l.disconnect().await;
    assert_eq!(l.told("Maybe not committed").len(), 1, "{:?}", l.told);

    for (auto, sql, known) in [
        (true, "UPDATE a SET b = 1 WHERE c = 1", false),
        (false, "UPDATE a SET b = 1 WHERE c = 1", true),
        (false, "CALL p()", false),
        (true, "SELECT 1", true),
    ] {
        let (mut l, tab) = sql_tab(auto).await;
        l.run(tab, sql).await;
        l.disconnect().await;
        let query = l.app.tab(tab).unwrap().kind.query().unwrap();
        let error = &query.error.as_ref().expect("an error").explained;
        assert_eq!(!error.text.contains("not known"), known, "{sql}: {error:?}");
        assert_eq!(error.title != "Maybe not done", known, "{sql}: {error:?}");
    }
}

/// The transaction of the newer session is another one.
#[tokio::test]
async fn a_late_answer_says_nothing_about_a_newer_session() {
    for commits in [false, true] {
        let (mut l, tab) = sql_tab(false).await;
        l.run(tab, "UPDATE a SET b = 1 WHERE c = 1").await;
        if commits {
            l.answer_all().await;
            let commit = true;
            l.send(Message::EndTransaction { tab, commit }).await;
        }
        let late = l.keep();
        l.give_up().await;
        l.run(tab, "UPDATE a SET b = 2 WHERE c = 1").await;
        l.answer_all().await;
        let open = |l: &Late| match &l.app.tab(tab).unwrap().kind {
            TabKind::Sql(s) => (s.tx.clone(), s.ending),
            _ => panic!("no SQL tab"),
        };
        let before = open(&l);
        assert!(before.0.open);
        l.deliver(late).await;
        assert_eq!(open(&l), before);
        if commits {
            assert_eq!(l.told("Committed").len(), 1, "{:?}", l.told);
        }
        // The button still works.
        let commit = true;
        l.send(Message::EndTransaction { tab, commit }).await;
        l.answer_all().await;
        assert!(!open(&l).0.open);
    }
}

/// A commit that is on its way when a newer one is asked for.
#[tokio::test]
async fn a_late_commit_does_not_end_the_wait_for_a_newer_one() {
    let (mut l, tab) = sql_tab(false).await;
    let commit = Message::EndTransaction { tab, commit: true };
    l.run(tab, "UPDATE a SET b = 1 WHERE c = 1").await;
    l.answer_all().await;
    l.send(commit.clone()).await;
    let late = l.keep();
    l.give_up().await;
    l.run(tab, "UPDATE a SET b = 2 WHERE c = 1").await;
    l.answer_all().await;
    l.send(commit).await;
    let newer = l.keep();
    l.deliver(late).await;
    let ending = |l: &Late| match &l.app.tab(tab).unwrap().kind {
        TabKind::Sql(s) => s.ending.is_some() && s.tx.open,
        _ => panic!("no SQL tab"),
    };
    assert!(ending(&l));
    l.deliver(newer).await;
    assert!(!ending(&l));
}

#[tokio::test]
async fn late_answers_about_a_table_count_only_for_their_own_question() {
    let mut l = Late::new().await;
    l.connect().await;
    l.answer_all().await;
    l.send(Message::Do(Action::OpenStructure {
        conn: l.conn,
        database: "shop".into(),
        table: "item".into(),
    }))
    .await;
    let tab = l.app.active_tab.unwrap();
    l.send(Message::CountRows(tab)).await;
    let late = l.keep();
    l.give_up().await;
    let state = |l: &Late| match &l.app.tab(tab).unwrap().kind {
        TabKind::Structure(s) => (
            matches!(s.structure, Load::Failed(_)),
            matches!(s.props, Load::Failed(_)),
            format!("{:?}", s.count),
        ),
        _ => panic!("no structure tab"),
    };
    let failed = state(&l);
    assert!(failed.0 && failed.1, "{failed:?}");
    l.host("second").await;
    l.send(Message::CountRows(tab)).await;
    l.answer_all().await;
    l.send(Message::CountRows(tab)).await;
    let newer = l.keep();
    let before = state(&l);
    l.deliver(late).await;
    assert_eq!(state(&l), before);
    l.deliver(newer).await;
    assert!(state(&l).2.contains("Done"), "{:?}", state(&l));
}

/// The rows of the table, which can be changed.
async fn table_with_key() -> (Late, TabId) {
    let mut l = Late::new().await;
    let tab = l.open_table().await;
    l.send(Message::Limit(tab, "1".into())).await;
    l.answer_all().await;
    l.load(tab).await;
    l.answer_all().await;
    assert!(l.app.can_change_rows(tab));
    (l, tab)
}

#[tokio::test]
async fn a_late_row_does_not_come_in_the_editor_of_another() {
    for add in [false, true] {
        let (mut l, tab) = table_with_key().await;
        l.send(Message::Do(Action::EditRow(tab, 0))).await;
        let late = l.keep();
        // Closed before the row was there.
        l.send(Message::Escape).await;
        assert!(l.app.row_editor.is_none());
        let next = match add {
            true => Action::AddRow(tab),
            false => Action::EditRow(tab, 0),
        };
        l.send(Message::Do(next)).await;
        let status = |l: &Late| match &l.app.row_editor.as_ref().unwrap().status {
            Status::Loading => "loading",
            Status::Ready => "ready",
            _ => "failed",
        };
        let before = status(&l);
        l.deliver(late).await;
        assert_eq!(status(&l), before);
        l.answer_all().await;
        assert_eq!(status(&l) == before, add);
    }
}

/// The first one was closed while it saved.
#[tokio::test]
async fn an_answer_to_a_save_leaves_the_editor_of_another_row_open() {
    for value in ["new", "no_such"] {
        let (mut l, tab) = table_with_key().await;
        l.send(Message::Do(Action::AddRow(tab))).await;
        for message in [
            RowEditorMessage::Line(0, value.into()),
            RowEditorMessage::Save,
        ] {
            l.send(Message::RowEditor(message)).await;
        }
        assert!(matches!(
            l.app.row_editor.as_ref().unwrap().status,
            Status::Saving
        ));
        let mut saved = l.keep();
        if value == "no_such"
            && let Some(Message::Answered {
                response: Response::EditDone { result, .. },
                ..
            }) = saved.first_mut()
        {
            *result = Err("no such value".into());
        }
        l.send(Message::RowEditor(RowEditorMessage::Cancel)).await;
        l.send(Message::Do(Action::AddRow(tab))).await;
        l.deliver(saved).await;
        let editor = l.app.row_editor.as_ref().expect("closed");
        assert!(matches!(editor.status, Status::Ready), "{value}");
        let title = match value {
            "new" => "Saved: ",
            _ => "Saving failed: ",
        };
        assert_eq!(l.told(title).len(), 1, "{:?}", l.told);
    }
}

#[tokio::test]
async fn a_late_delete_is_told_and_does_not_end_a_newer_one() {
    let (mut l, tab) = table_with_key().await;
    let delete = [
        Message::Do(Action::DeleteRow(tab, 0)),
        Message::ConfirmDelete,
    ];
    l.deliver(delete.to_vec()).await;
    assert!(l.app.deleting.is_some());
    let late = l.keep();
    l.give_up().await;
    assert!(l.app.deleting.is_none());
    l.load(tab).await;
    l.answer_all().await;
    l.deliver(delete.to_vec()).await;
    let newer = l.keep();
    l.deliver(late).await;
    assert!(l.app.deleting.is_some() && l.app.confirm_delete.is_some());
    assert!(!l.busy(tab), "it loads nothing");
    let told = l.told("Saved: ");
    assert_eq!(told.len(), 1);
    assert!(told[0].contains("did not wait"), "{told:?}");
    l.deliver(newer).await;
    assert!(l.app.deleting.is_none());
    assert_eq!(l.told("Saved: ").len(), 2);
}

/// Rows are changed by the key in it, so it has to be of the same server.
#[tokio::test]
async fn a_structure_of_the_older_server_is_not_used() {
    for host in HOSTS {
        let mut l = Late::new().await;
        let tab = l.open_table().await;
        // Connecting comes first, and then the questions of the tab.
        while l.held.len() == 1 {
            let next = l.held.remove(0);
            l.send(next).await;
        }
        let of_structure = |m: &Message| format!("{m:?}").contains("response: Structure(");
        let (late, others) = l.keep().into_iter().partition(of_structure);
        l.held = others;
        assert_eq!(Vec::len(&late), 1);
        l.answer_all().await;
        l.disconnect().await;
        l.host(host).await;
        l.connect().await;
        l.answer_all().await;
        l.deliver(late).await;
        let ready = matches!(l.app.data_tab(tab).unwrap().structure, Load::Ready(_));
        assert!(!ready, "{host}");
        l.load(tab).await;
        l.answer_all().await;
        assert!(l.app.can_change_rows(tab), "{host}");
    }
}

/// It was finishing when the connection was closed.
#[tokio::test]
async fn a_late_copy_is_not_taken_for_a_newer_one() {
    let (mut l, tab) = table_with_key().await;
    l.send(Message::CopyResult(tab)).await;
    assert!(l.busy(tab));
    let late = l.keep();
    l.give_up().await;
    assert!(!l.busy(tab));
    l.load(tab).await;
    l.answer_all().await;
    l.send(Message::CopyResult(tab)).await;
    assert!(l.busy(tab));
    let newer = l.keep();
    l.deliver(late).await;
    assert!(l.busy(tab));
    assert_eq!(l.told("Copied to clipboard").len(), 0);
    let told = l.told("Not on the clipboard");
    assert!(
        told.len() == 1 && told[0].contains("did not wait"),
        "{told:?}"
    );
    l.deliver(newer).await;
    assert!(!l.busy(tab));
    assert_eq!(l.told("Copied to clipboard").len(), 1, "{:?}", l.told);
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
}

/// The user does anything at any moment, and answers come in any order. Rows
/// without a note always belong to the fields and to the server in view.
#[tokio::test]
async fn rows_without_a_note_are_what_they_seem() {
    let mut views = [0, 0];
    for seed in 1..=600 {
        let mut dice = Dice(seed * 0x9E37_79B9_7F4A);
        let mut l = Late::new().await;
        let table = l.open_table().await;
        let sql = l.open_sql("SELECT 0").await;
        let mut ran = String::new();
        let mut steps: Vec<String> = Vec::new();
        for step in 0..60 {
            let mut say = |what: String| steps.push(what);
            match dice.below(12) {
                0 | 1 => {
                    let texts = ["", "id = 1", "id = 2", "no_such = 3"];
                    let text = texts[dice.below(texts.len())];
                    say(format!("type {text}"));
                    l.filter(table, text).await;
                }
                2 | 3 => {
                    say("load".into());
                    l.load(table).await;
                }
                4 | 5 => {
                    let what = ["SELECT", "UPDATE a SET b = 1 WHERE c =", "SELECT no_such +"];
                    let text = format!("{} {step}", what[dice.below(what.len())]);
                    say(format!("run {text}"));
                    let started = !l.busy(sql);
                    l.run(sql, &text).await;
                    if started && l.busy(sql) {
                        ran = text;
                    }
                }
                6 => {
                    say("disconnect".into());
                    l.disconnect().await;
                }
                7 => {
                    say("connect".into());
                    l.connect().await;
                }
                8 => {
                    let host = ["first", "second", "nowhere"][dice.below(3)];
                    say(format!("host {host}"));
                    l.host(host).await;
                }
                _ if l.held.is_empty() => {}
                _ => {
                    let i = dice.below(l.held.len());
                    let message = l.held.remove(i);
                    say(format!("answer {message:?}"));
                    l.send(message).await;
                }
            }
            check(&l, table, sql, &ran, &mut views).unwrap_or_else(|e| {
                panic!("seed {seed}: {e}\n{}", steps.join("\n"));
            });
        }
        l.answer_all().await;
        assert!(!l.busy(table) && !l.busy(sql), "seed {seed} never ends");
    }
    assert!(
        views.iter().all(|n| *n > 500),
        "it saw too little: {views:?}"
    );
}

fn check(
    l: &Late,
    table: TabId,
    sql: TabId,
    ran: &str,
    views: &mut [usize; 2],
) -> Result<(), String> {
    let data = l.app.data_tab(table).unwrap();
    if let Some((host, shown)) = l.in_view(table)
        && !l.app.rows_outdated(table)
        && data.from_before().is_none()
    {
        views[0] += 1;
        let filter = data.filter.text();
        let filter = match filter.trim() {
            "" => String::new(),
            filter => format!(" WHERE {filter}"),
        };
        let expected = format!("SELECT * FROM shop.item{filter} LIMIT 200");
        if (host.as_str(), &shown) != (l.host_now(), &expected) {
            return Err(format!("{host}: {shown}, not {}: {expected}", l.host_now()));
        }
    }
    if let Some((host, shown)) = l.in_view(sql)
        && !l.app.rows_outdated(sql)
    {
        views[1] += 1;
        if (host.as_str(), shown.as_str()) != (l.host_now(), ran) {
            return Err(format!("{host}: {shown}, not {}: {ran}", l.host_now()));
        }
    }
    Ok(())
}
