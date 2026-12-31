//! Background worker: it owns the ports, and all database I/O runs as async
//! tasks on the tokio runtime, so the UI thread never blocks. Work on many rows
//! or on SQL of any length is in `jobs`. The UI sends [`Request`]s and gets a [`Response`] back as a
//! message.
//!
//! What has to happen before the window opens is in [`Start`] and
//! [`before_start`].

use std::any::Any;
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::panic::AssertUnwindSafe;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use datadam_core::domain::failure::Failure;
use datadam_core::domain::{
    AppConfig, Bin, Cell, FirstRows, ForeignKey, PeekRow, ResultSet, RowEdit, RowKey, Rows, Schema,
    Script, ServerInfo, Settings, Sort, TableInfo, TableProps, TableStructure,
};
use datadam_core::domain::{ConnId, ConnectionConfig, ConnectionMode, Dialect};
use datadam_core::domain::{Progress, Release, Version};
use datadam_core::error::{DbError, OnlyOnce, SecretError, UpdateError};
use datadam_core::ports::{
    Connector, Database, ExportFiles, Installer, Ports, ReleaseSource, SecretStore, Session,
};
use datadam_core::usecase::complete::TableClause;
use datadam_core::usecase::export_all::{ExportJob, Exported, export_all};
use datadam_core::usecase::row_graph::{Answer, Lookup, LookupError, Wanted};
use datadam_core::usecase::stop::STOPPED;
use datadam_core::usecase::update;

use futures_util::FutureExt;
use futures_util::future::join_all;

use conns::{Conns, Open};
use saving::Saving;

mod connector;
mod conns;
mod jobs;
mod results;
mod saving;
mod start;

pub use connector::DriverConnector;
pub use jobs::{Analysis, LoadedExport, Pick, TextOf};
pub use results::Results;
pub use saving::Saved;
pub use start::{First, Start, before_start};

/// The version of this program.
pub fn version() -> Version {
    env!("CARGO_PKG_VERSION")
        .parse()
        .expect("the workspace version is major.minor.patch")
}

pub type TabId = u64;

#[derive(Debug)]
pub enum Request {
    /// Connects; with `from_keychain` the password is read from the keychain first.
    /// `attempt` goes up with every one, for all connections together. A later one
    /// ends those before it: what they open is closed again, in whatever order the
    /// requests get here.
    Connect {
        cfg: ConnectionConfig,
        from_keychain: bool,
        attempt: u64,
    },
    /// Ends the connection, also one that is still being made: every attempt up to
    /// this one.
    Disconnect {
        conn: ConnId,
        up_to: u64,
    },
    TestConnection {
        cfg: ConnectionConfig,
        from_keychain: bool,
    },
    /// Stores (`Some`) or removes (`None`) a connection's password in the
    /// keychain. An empty one says that the account has no password.
    SavePassword(ConnId, Option<String>),
    ListDatabases(ConnId),
    ListTables {
        conn: ConnId,
        database: String,
    },
    LoadStructure {
        conn: ConnId,
        tab: TabId,
        database: String,
        table: String,
    },
    TableProps {
        conn: ConnId,
        tab: TabId,
        database: String,
        table: String,
    },
    CountRows {
        conn: ConnId,
        tab: TabId,
        database: String,
        table: String,
    },
    /// Writes loaded rows to a file, until it is stopped.
    ExportLoaded(LoadedExport),
    /// Runs one query again and writes all its rows, until its job is stopped.
    ExportAll {
        conn: ConnId,
        tab: TabId,
        job: ExportJob,
        /// The number of the copy this is, when it goes to the clipboard.
        copy: Option<u64>,
        not_on_new: Option<String>,
        /// Else the session is closed after it.
        keep_session: bool,
    },
    /// Reads the SQL that the user asked to run and decides, for each mode of a
    /// connection, whether it may run. Sends nothing to a server. `number` comes
    /// back in the answer.
    Analyse {
        tab: TabId,
        number: u64,
        pick: Pick,
        dialect: Dialect,
    },
    /// Runs SQL from a SQL tab on that tab's own session (opened on first
    /// use); with `begin` a transaction is started first.
    Execute {
        conn: ConnId,
        tab: TabId,
        database: Option<String>,
        sql: Arc<Script>,
        max_rows: usize,
        begin: bool,
        /// It ran before, and now more of its rows are wanted: see
        /// [`Session::run_again`].
        again: bool,
        /// Why this may not run on a new session: that starts in another
        /// database than the user was shown.
        not_on_new: Option<String>,
        /// Gets the first rows while the others come in.
        first: Arc<FirstRows>,
        /// The rows there are, when it is asked for more.
        after: Option<Rows>,
    },
    /// Sorts the rows of a tab. `generation` comes back in the answer, which
    /// says whether they are still shown.
    Sort {
        tab: TabId,
        generation: u64,
        rows: Rows,
        sort: Sort,
    },
    /// Puts a long pasted `text` on one line, to go behind `before` in a field
    /// of a data tab. `number` comes back in the answer.
    OneLine {
        tab: TabId,
        clause: TableClause,
        number: u64,
        dialect: Dialect,
        before: String,
        text: Arc<String>,
    },
    /// Makes a text to copy. `number` and `label` come back in the answer.
    MakeText {
        number: u64,
        what: TextOf,
        /// What it is, for the notification.
        label: String,
    },
    /// Commits (`commit`) or rolls back the transaction of a tab's session.
    EndTransaction {
        tab: TabId,
        commit: bool,
    },
    /// Closes a tab's session, rolling back what is open.
    CloseSession(TabId),
    /// Loads table data; the driver builds the SELECT itself.
    SelectTable {
        conn: ConnId,
        tab: TabId,
        database: String,
        table: String,
        filter: String,
        order_by: String,
        limit: usize,
        /// A read-only connection refuses a filter or order that writes.
        mode: ConnectionMode,
    },
    /// Loads one row, untruncated, for the row editor. `number` comes back in the
    /// answer, which says which dialog it is for.
    FetchRow {
        conn: ConnId,
        number: u64,
        database: String,
        table: String,
        key: RowKey,
    },
    /// Loads the foreign keys of a database. `round` comes back in the answer,
    /// which says whether that is still wanted.
    ForeignKeys {
        conn: ConnId,
        round: u64,
        database: String,
    },
    /// Loads the names of all tables and columns of a database. `round` is as
    /// in `ForeignKeys`.
    LoadSchema {
        conn: ConnId,
        round: u64,
        database: String,
    },
    /// Loads the row a foreign key value refers to (`peek` identifies the request).
    FetchReferenced {
        conn: ConnId,
        peek: u64,
        database: String,
        table: String,
        key: RowKey,
    },
    /// Looks up something for the drawing of related rows in a tab.
    RowLookup {
        conn: ConnId,
        tab: TabId,
        round: u64,
        lookup: Lookup,
    },
    /// Changes, adds or deletes a row.
    ApplyEdit {
        conn: ConnId,
        tab: TabId,
        /// Of all changes. Comes back with the answer, which there always is.
        number: u64,
        edit: RowEdit,
    },
    CheckUpdate,
    /// Downloads a release and makes it ready to install.
    PrepareUpdate(Release, Arc<Progress>),
    InstallUpdate,
    /// Starts the version that is now on disk.
    RelaunchUpdate,
    /// Writes the saved connections. `number` goes up with every save: an
    /// older one never replaces a newer one.
    SaveConfig {
        number: u64,
        config: AppConfig,
    },
    /// Writes the settings; `number` is as in `SaveConfig`.
    SaveSettings {
        number: u64,
        settings: Settings,
    },
    /// Removes what updating left behind. A version that waits stays, unless
    /// `staged_too`.
    CleanUpUpdate {
        staged_too: bool,
    },
}

/// Why the keychain gave no password to connect with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoPassword {
    /// Nothing is known: neither a password, nor that there is none.
    NotFound,
    Failed(SecretError),
}

impl NoPassword {
    /// Whether there is certainly nothing saved that can still be used.
    pub fn is_certain(&self) -> bool {
        matches!(self, Self::NotFound | Self::Failed(SecretError::Lost))
    }
}

impl fmt::Display for NoPassword {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound => f.write_str("There is no saved password for this connection"),
            Self::Failed(e) => e.fmt(f),
        }
    }
}

impl From<SecretError> for NoPassword {
    fn from(e: SecretError) -> Self {
        Self::Failed(e)
    }
}

/// Why a change of a row, or a Commit or Rollback, was not done, as far as that is
/// known.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditError {
    /// Nothing was changed.
    Failed(String),
    /// The change was sent, and nobody can tell whether it was made.
    Unknown(String),
}

impl From<&str> for EditError {
    fn from(e: &str) -> Self {
        Self::Failed(e.into())
    }
}

#[derive(Debug, Clone)]
pub enum Response {
    Connected(ConnId, Result<ServerInfo, String>),
    /// The keychain could not provide the password: the app has to ask for it.
    NeedPassword(ConnId, NoPassword),
    PasswordSaved(ConnId, Result<(), String>),
    PasswordRemoved(ConnId, Result<(), String>),
    Disconnected(ConnId),
    TestResult(Result<ServerInfo, String>),
    Databases(ConnId, Result<Vec<String>, String>),
    Tables(ConnId, String, Result<Vec<TableInfo>, String>),
    Structure(TabId, Result<TableStructure, String>),
    TableProps(TabId, Result<Box<TableProps>, String>),
    RowCount(TabId, Result<u64, String>),
    /// The answer to `Analyse`. An error says why the SQL could not be read:
    /// then it must not run.
    Analysed {
        tab: TabId,
        number: u64,
        found: Result<Analysis, String>,
    },
    QueryDone {
        tab: TabId,
        sql: Arc<Script>,
        result: Result<Results, Box<Failure>>,
        /// The tab's session dropped (and with it any open transaction); the
        /// next run opens a new one.
        lost_session: bool,
        /// Whether the server has a transaction open on the tab's session
        /// after the run, if it could tell (`Some(false)` without a session).
        in_transaction: Option<bool>,
        /// Where the tab's session is now. `None` when nothing was run on one,
        /// and for PostgreSQL.
        session_database: Option<SessionDatabase>,
    },
    Sorted {
        tab: TabId,
        generation: u64,
        sort: Sort,
        rows: Result<Rows, String>,
    },
    OnOneLine {
        tab: TabId,
        clause: TableClause,
        number: u64,
        /// `None` when it would mean something else on one line.
        line: Result<Option<String>, String>,
    },
    TextMade {
        number: u64,
        label: String,
        /// With its number of characters.
        text: Result<(String, usize), String>,
    },
    /// The file that was written.
    ExportedLoaded(Result<PathBuf, String>),
    /// The answer to `ExportAll`.
    Exported {
        tab: TabId,
        sql: Arc<Script>,
        /// As in the request.
        copy: Option<u64>,
        result: Result<Exported, DbError>,
        /// These two are as in `QueryDone`.
        lost_session: bool,
        in_transaction: Option<bool>,
    },
    TransactionEnded {
        tab: TabId,
        commit: bool,
        result: Result<(), EditError>,
        /// As in `QueryDone`, after the commit or rollback.
        in_transaction: Option<bool>,
        /// As in `QueryDone`.
        lost_session: bool,
    },
    SessionClosed(TabId),
    RowFetched {
        number: u64,
        result: Result<Vec<Cell>, String>,
    },
    ForeignKeys {
        conn: ConnId,
        round: u64,
        database: String,
        result: Result<Vec<ForeignKey>, String>,
    },
    SchemaLoaded {
        conn: ConnId,
        round: u64,
        database: String,
        result: Result<Arc<Schema>, String>,
    },
    Referenced(u64, Result<Option<PeekRow>, String>),
    RowLookup {
        conn: ConnId,
        tab: TabId,
        round: u64,
        lookup: Lookup,
        answer: Answer,
    },
    EditDone {
        conn: ConnId,
        tab: TabId,
        number: u64,
        edit: RowEdit,
        result: Result<u64, EditError>,
    },
    UpdateChecked(Result<Release, UpdateError>),
    UpdatePrepared(Result<(), UpdateError>),
    UpdateInstalled(Result<Version, UpdateError>),
    UpdateRelaunched(Result<(), UpdateError>),
    UpdateCleanedUp,
    Saved {
        what: Saved,
        /// With where the settings are kept that could not be read.
        result: Result<Option<String>, String>,
    },
}

/// Where the session of a SQL tab on MySQL or MariaDB is.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum SessionDatabase {
    /// There is no session: the next one starts in the database from the
    /// settings.
    #[default]
    FromSettings,
    In(Option<String>),
    Unknown,
}

async fn load_schema(
    conn: &dyn Database,
    database: &str,
    bin: &Bin,
) -> Result<Arc<Schema>, DbError> {
    let tables = conn.list_tables(database).await?;
    let columns = conn.columns(database).await?;
    // Without the keys there are still names to suggest.
    let keys = conn.foreign_keys(database).await.unwrap_or_default();
    let mut schema = Schema::new(tables, columns, keys);
    schema.free_on(bin);
    Ok(Arc::new(schema))
}

/// `sets` as they go to the app. It asks for the widest values when it draws the
/// rows: they are worked out here, once. And the rows go to `bin` in the end.
fn for_app(mut sets: Vec<ResultSet>, bin: &Bin) -> Vec<ResultSet> {
    for set in &mut sets {
        set.rows.widest();
        set.rows.free_on(bin);
    }
    sets
}

/// Starts the thread that frees what the app is done with.
fn freeing() -> Bin {
    let (bin, thrown_away) = Bin::new();
    // Without the thread nobody receives, and all is freed in place.
    let _ = std::thread::Builder::new()
        .name("freeing".into())
        .spawn(move || thrown_away.into_iter().for_each(drop));
    bin
}

/// The session of a SQL tab.
#[derive(Clone)]
struct TabSession {
    conn: ConnId,
    /// Which connect it is of.
    attempt: u64,
    session: Arc<dyn Session>,
    /// What the server said last: a transaction is open.
    in_transaction: bool,
}

/// The sessions of the SQL tabs, and the tabs that were closed: tab ids are
/// never reused, so a closed tab must never get a session again (a run still
/// on its way would otherwise leave one open, with its locks).
#[derive(Default)]
struct Sessions {
    open: HashMap<TabId, TabSession>,
    closed: HashSet<TabId>,
}

impl Sessions {
    /// The sessions that `which` picks. Their tabs have none any more.
    fn take(&mut self, which: impl Fn(TabId, &TabSession) -> bool) -> Vec<Arc<dyn Session>> {
        let taken = self.open.extract_if(|tab, s| which(*tab, s));
        taken.map(|(_, s)| s.session).collect()
    }
}

type SessionMap = Arc<Mutex<Sessions>>;

/// What the user hears of something that panicked.
const PANICKED: &str = "Something went wrong in Datadam";

/// How long closing a connection may take before we give up on it.
const CLOSE_TIMEOUT: Duration = Duration::from_secs(2);

/// Owns the open connections. [`Worker::run`] turns a [`Request`] into a
/// future that the UI runtime executes off the UI thread.
pub struct Worker(Env);

/// What a request runs with.
#[derive(Clone)]
struct Env {
    conns: Conns,
    sessions: SessionMap,
    connector: Arc<dyn Connector>,
    secrets: Arc<dyn SecretStore>,
    releases: Arc<dyn ReleaseSource>,
    installer: Arc<dyn Installer>,
    exports: Arc<dyn ExportFiles>,
    bin: Bin,
    saving: Saving,
    /// Held by the job that uses the update folder: one at a time, in order.
    installing: Arc<tokio::sync::Mutex<()>>,
}

impl Worker {
    pub fn new(ports: Ports) -> Self {
        Self(Env {
            conns: Conns::default(),
            sessions: SessionMap::default(),
            connector: ports.connector,
            secrets: ports.secrets,
            releases: ports.releases,
            installer: ports.installer,
            exports: ports.exports,
            bin: freeing(),
            saving: Saving::new(ports.config, ports.settings),
            installing: Arc::default(),
        })
    }

    /// Frees what takes long to free, on another thread.
    pub fn free(&self, data: impl Any + Send) {
        self.0.bin.free(data);
    }

    pub fn run(&self, req: Request) -> impl Future<Output = Response> + Send + 'static {
        handle(req, self.0.clone())
    }
}

/// Runs a blocking keychain call off the async runtime's threads. The app waits for
/// an answer, also when the call panics.
async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, SecretError> + Send + 'static,
) -> Result<T, SecretError> {
    let done = tokio::task::spawn_blocking(f).await;
    done.unwrap_or_else(|_| Err(SecretError::Other(PANICKED.into())))
}

/// Runs a blocking update call that changes the app on disk or starts it:
/// quitting waits for it. It has the update folder to itself, once `installing` is
/// free. It always gives an answer, also when the call panics: the app waits for one.
async fn updating<T: Send + 'static>(
    installing: Arc<tokio::sync::Mutex<()>>,
    f: impl FnOnce() -> Result<T, UpdateError> + Send + 'static,
) -> Result<T, UpdateError> {
    let turn = installing.lock_owned().await;
    let done = tokio::task::spawn_blocking(move || {
        let _turn = turn;
        f()
    });
    done.await.unwrap_or_else(|_| Err(update_panicked()))
}

/// Like [`updating`], for calls that wait for the network: quitting does not wait
/// until that gives up. It takes no turn.
async fn downloading<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, UpdateError> + Send + 'static,
) -> Result<T, UpdateError> {
    let done = jobs::on_own_thread("update", f).await;
    done.unwrap_or_else(|| Err(update_panicked()))
}

/// What the user hears when an update call panicked.
fn update_panicked() -> UpdateError {
    UpdateError::Install(PANICKED.into())
}

/// Fills in the password from the keychain. One that is not there is never
/// taken for an empty one.
async fn with_keychain_password(
    secrets: &Arc<dyn SecretStore>,
    mut cfg: ConnectionConfig,
    from_keychain: bool,
) -> Result<ConnectionConfig, NoPassword> {
    if from_keychain {
        let id = cfg.id;
        let secrets = secrets.clone();
        let saved = blocking(move || secrets.get(id)).await?;
        cfg.password = saved.ok_or(NoPassword::NotFound)?;
    }
    Ok(cfg)
}

fn err(e: DbError) -> String {
    e.to_string()
}

/// The tab's session on `conn`, opened if it has none (or one on another
/// connection, which is closed first). An idle session is checked first and
/// quietly replaced when the server dropped it; one with an open transaction
/// is used as it is, so losing it is reported. With `not_on_new` it is not
/// replaced: that is then the error.
///
/// `used` is what was asked something, also when this fails or panics. The
/// connection can end meanwhile, and the tab can get a session on the next one:
/// that is not for what was asked before.
async fn session(
    conns: &Conns,
    sessions: &SessionMap,
    (conn, tab): (ConnId, TabId),
    not_on_new: Option<String>,
    used: &mut Option<Arc<dyn Session>>,
) -> Result<Arc<dyn Session>, DbError> {
    let gone = || DbError::Other("The tab or its connection was closed".into());
    let asked_on = conns.open(conn).map(|o| o.attempt);
    let existing = sessions.lock().unwrap().open.get(&tab).cloned();
    if let Some(t) = existing {
        if t.conn == conn {
            *used = Some(t.session.clone());
            if t.in_transaction {
                return Ok(t.session);
            }
            match t.session.in_transaction().await {
                Ok(open) if set_in_transaction(sessions, tab, &t.session, open) => {
                    return Ok(t.session);
                }
                Ok(_) => return Err(gone()),
                Err(DbError::Unreachable(_)) => {}
                Err(e) => return Err(e),
            }
        }
        forget(sessions, tab, &t.session).await;
    }
    if sessions.lock().unwrap().closed.contains(&tab) {
        return Err(DbError::Other("The tab was closed".into()));
    }
    let Some(Open { attempt, db, .. }) = conns.open(conn) else {
        return Err(DbError::Unreachable("Not connected".into()));
    };
    if asked_on != Some(attempt) {
        return Err(gone());
    }
    if let Some(reason) = not_on_new {
        return Err(DbError::OnlyOnce(OnlyOnce::SessionClosed(reason)));
    }
    let s = db.open_session().await?;
    // The tab may have closed, or the connection gone, while it opened.
    let kept = {
        let mut map = sessions.lock().unwrap();
        let current = conns.open(conn);
        let still = !map.closed.contains(&tab)
            && !map.open.contains_key(&tab)
            && current.is_some_and(|o| o.attempt == attempt);
        if still {
            map.open.insert(
                tab,
                TabSession {
                    conn,
                    attempt,
                    session: s.clone(),
                    in_transaction: false,
                },
            );
        }
        still
    };
    if !kept {
        let _ = tokio::time::timeout(CLOSE_TIMEOUT, s.close()).await;
        return Err(gone());
    }
    *used = Some(s.clone());
    Ok(s)
}

/// Whether the tab still has this session.
fn is_of(sessions: &Sessions, tab: TabId, session: &Arc<dyn Session>) -> bool {
    let open = sessions.open.get(&tab);
    open.is_some_and(|t| Arc::ptr_eq(&t.session, session))
}

/// Remembers what `session` said of itself. Says whether it is still the tab's.
fn set_in_transaction(
    sessions: &SessionMap,
    tab: TabId,
    session: &Arc<dyn Session>,
    open: bool,
) -> bool {
    let mut map = sessions.lock().unwrap();
    let current = is_of(&map, tab, session);
    if let Some(t) = map.open.get_mut(&tab).filter(|_| current) {
        t.in_transaction = open;
    }
    current
}

/// Drops `session` from the tab (if it is still the tab's) and closes it.
async fn forget(sessions: &SessionMap, tab: TabId, session: &Arc<dyn Session>) {
    {
        let mut map = sessions.lock().unwrap();
        if is_of(&map, tab, session) {
            map.open.remove(&tab);
        }
    }
    let _ = tokio::time::timeout(CLOSE_TIMEOUT, session.close()).await;
}

/// What the tab has after something was done on a session.
enum Now {
    /// That session.
    Same(Arc<dyn Session>),
    /// None: it was closed, or never came.
    None,
    /// One of a later connection, of which that says nothing.
    Another,
}

fn now(sessions: &SessionMap, tab: TabId, used: Option<&Arc<dyn Session>>) -> Now {
    let map = sessions.lock().unwrap();
    match (map.open.get(&tab), used) {
        (None, _) => Now::None,
        (Some(t), Some(used)) if Arc::ptr_eq(&t.session, used) => Now::Same(t.session.clone()),
        (Some(_), _) => Now::Another,
    }
}

/// Where the session of a run in `chosen` is after it. The server is only asked
/// when nothing was chosen; else it is there, as far as the SQL can tell.
async fn session_database(
    conns: &Conns,
    sessions: &SessionMap,
    (conn, tab): (ConnId, TabId),
    used: Option<&Arc<dyn Session>>,
    chosen: Option<&str>,
    sql: &Script,
    ok: bool,
) -> Option<SessionDatabase> {
    let session = match now(sessions, tab, used) {
        Now::Same(session) => session,
        Now::None => return Some(SessionDatabase::FromSettings),
        Now::Another => return None,
    };
    let dialect = conns.get(conn).ok()?.server_info().flavor.dialect();
    if dialect != Dialect::MySql {
        return None;
    }
    Some(match chosen.filter(|d| !d.is_empty()) {
        None => match session.current_database().await {
            Ok(database) => SessionDatabase::In(database),
            Err(_) => SessionDatabase::Unknown,
        },
        Some(chosen) if ok && !sql.may_change_database() => {
            SessionDatabase::In(Some(chosen.into()))
        }
        // A run that failed may not even have come there.
        Some(_) => SessionDatabase::Unknown,
    })
}

/// Closes sessions, all at the same time: a server that does not answer costs one
/// time limit, not one for each.
async fn close_all(closing: Vec<Arc<dyn Session>>) {
    let closing = closing
        .iter()
        .map(|s| tokio::time::timeout(CLOSE_TIMEOUT, s.close()));
    join_all(closing).await;
}

/// Changes a row. The app waits for the answer with a dialog that can do nothing else,
/// so there always is one: also when the driver panics, and when the server does not
/// answer and the connection ends.
async fn apply_edit(conns: &Conns, conn: ConnId, edit: &RowEdit) -> Result<u64, EditError> {
    let Some(mut open) = conns.open(conn) else {
        return Err("Not connected".into());
    };
    let db = open.db.clone();
    let change = AssertUnwindSafe(db.apply_edit(edit)).catch_unwind();
    let given_up = async {
        open.ended().await;
        // As long as closing takes, it may still be done.
        tokio::time::sleep(CLOSE_TIMEOUT).await;
    };
    tokio::select! {
        biased;
        done = change => match done {
            Ok(Ok(count)) => Ok(count),
            // The server can have made the change before it was gone.
            Ok(Err(e @ DbError::Unreachable(_))) => Err(EditError::Unknown(err(e))),
            Ok(Err(e)) => Err(EditError::Failed(err(e))),
            Err(_) => Err(EditError::Unknown(PANICKED.into())),
        },
        () = given_up => Err(EditError::Unknown("The connection was closed".into())),
    }
}

/// Ends the connects up to this one: from now on nothing starts on what they opened,
/// and no tab goes on in a session of it. What comes back closes all that. A driver
/// that panics stops nothing there: there is somebody who waits for the answer.
fn end_connection(
    conns: &Conns,
    sessions: &SessionMap,
    id: ConnId,
    up_to: u64,
) -> impl Future<Output = ()> + Send + 'static {
    // Forgotten first, so no session opens on it anymore.
    let conn = conns.end(id, up_to);
    let of_it = |_, s: &TabSession| s.conn == id && s.attempt <= up_to;
    let closing = sessions.lock().unwrap().take(of_it);
    async move {
        let close = async {
            if let Some(conn) = conn {
                close_connection(&*conn).await;
            }
        };
        tokio::join!(caught(close_all(closing)), close);
    }
}

async fn close_connection(conn: &dyn Database) {
    caught(tokio::time::timeout(CLOSE_TIMEOUT, conn.close())).await;
}

/// Asks a driver something. When it panics, that is the error.
async fn asked<T>(question: impl Future<Output = Result<T, DbError>>) -> Result<T, DbError> {
    finished(question).await.0
}

/// Like [`asked`]. Also says for [`after_run`] whether the server was unreachable,
/// and `None` when it panicked.
async fn finished<T>(
    what: impl Future<Output = Result<T, DbError>>,
) -> (Result<T, DbError>, Option<bool>) {
    match AssertUnwindSafe(what).catch_unwind().await {
        Ok(result) => {
            let unreachable = matches!(result, Err(DbError::Unreachable(_)));
            (result, Some(unreachable))
        }
        Err(_) => (Err(DbError::Other(PANICKED.into())), None),
    }
}

/// Waits for something of which only the end counts, also when that is a panic.
async fn caught(what: impl Future) {
    let _ = AssertUnwindSafe(what).catch_unwind().await;
}

async fn row_lookup(conns: &Conns, conn: ConnId, lookup: &Lookup) -> Answer {
    let failed = |e| match e {
        DbError::TimedOut(_) => LookupError::TimedOut,
        e => LookupError::Failed(err(e)),
    };
    let time = lookup.time_limit;
    match &lookup.wanted {
        Wanted::Relations { database, table } => {
            let found = async {
                conns
                    .get(conn)?
                    .table_relations(database, table, time)
                    .await
            };
            Answer::Relations(asked(found).await.map_err(failed))
        }
        Wanted::Row {
            database,
            table,
            key,
        } => {
            let found = async {
                let db = conns.get(conn)?;
                db.fetch_referenced(database, table, key, Some(time)).await
            };
            Answer::Row(asked(found).await.map_err(failed))
        }
        Wanted::Referring {
            database,
            table,
            key,
            limit,
        } => {
            let found = async {
                let db = conns.get(conn)?;
                db.fetch_referring(database, table, key, *limit, time).await
            };
            Answer::Referring(asked(found).await.map_err(failed))
        }
    }
}

/// Whether the session was lost in a run that ended with the server `unreachable`,
/// which closes it, and whether a transaction is open on it now. A session that
/// panicked, in the run (`None`) or here, may be halfway through something: that is
/// closed too.
///
/// All of that is about the session that was `used`. A run can outlive its
/// connection, and then its transaction is gone, whatever the tab has by now: that
/// can be another session, with a transaction that this must not end.
async fn after_run(
    sessions: &SessionMap,
    tab: TabId,
    used: Option<&Arc<dyn Session>>,
    unreachable: Option<bool>,
) -> (bool, Option<bool>) {
    let session = match now(sessions, tab, used) {
        Now::Same(session) => session,
        Now::None | Now::Another => return (false, Some(false)),
    };
    if unreachable == Some(false) {
        let asked = AssertUnwindSafe(session.in_transaction()).catch_unwind();
        if let Ok(answer) = asked.await {
            let open = answer.ok();
            if let Some(open) = open {
                set_in_transaction(sessions, tab, &session, open);
            }
            // It can have been closed while it was asked.
            return match now(sessions, tab, used) {
                Now::Same(_) => (false, open),
                Now::None | Now::Another => (false, Some(false)),
            };
        }
    }
    let lost = is_of(&sessions.lock().unwrap(), tab, &session);
    // Forgotten before it is closed, which may panic as well.
    caught(forget(sessions, tab, &session)).await;
    (lost, lost.then_some(false))
}

/// A session that is lost while its query runs again gives the same reason as
/// one that was gone before.
fn say_closed(e: DbError, reason: Option<String>) -> DbError {
    match (e, reason) {
        (DbError::Unreachable(_), Some(reason)) => {
            DbError::OnlyOnce(OnlyOnce::SessionClosed(reason))
        }
        (e, _) => e,
    }
}

async fn handle(req: Request, env: Env) -> Response {
    let Env {
        conns,
        sessions,
        connector,
        secrets,
        releases,
        installer,
        exports,
        bin,
        saving,
        installing,
    } = env;
    match req {
        Request::SaveConfig { number, config } => Response::Saved {
            what: Saved::Config,
            result: saving.config(number, config).await,
        },
        Request::SaveSettings { number, settings } => Response::Saved {
            what: Saved::Settings,
            result: saving.settings(number, settings).await,
        },
        Request::CheckUpdate => {
            Response::UpdateChecked(downloading(move || releases.latest()).await)
        }
        Request::PrepareUpdate(release, progress) => {
            let turn = installing.lock_owned().await;
            let prepare = move || {
                let _turn = turn;
                let current = version();
                update::prepare(&*releases, &*installer, current, &release, &progress)
            };
            Response::UpdatePrepared(downloading(prepare).await)
        }
        Request::InstallUpdate => {
            Response::UpdateInstalled(updating(installing, move || installer.install()).await)
        }
        Request::RelaunchUpdate => {
            Response::UpdateRelaunched(updating(installing, move || installer.relaunch()).await)
        }
        Request::CleanUpUpdate { staged_too } => {
            let clean_up = move || {
                if staged_too || installer.staged().is_none() {
                    installer.clean_up();
                }
                Ok(())
            };
            // Nothing depends on it: what is left goes the next time.
            let _ = updating(installing, clean_up).await;
            Response::UpdateCleanedUp
        }
        Request::Connect {
            cfg,
            from_keychain,
            attempt,
        } => {
            let id = cfg.id;
            // The app does not wait for this answer any more.
            let given_up = || Response::Connected(id, Err("The connection was closed".into()));
            // A server that does not answer any more must not hold up the next one.
            let older = attempt.saturating_sub(1);
            tokio::spawn(end_connection(&conns, &sessions, id, older));
            let cfg = with_keychain_password(&secrets, cfg, from_keychain).await;
            // A password does not go to a server that was given up.
            if conns.is_over(id, attempt) {
                return given_up();
            }
            let cfg = match cfg {
                Ok(cfg) => cfg,
                Err(e) => return Response::NeedPassword(id, e),
            };
            let db = match asked(connector.connect(&cfg)).await {
                Ok(db) => db,
                Err(e) => return Response::Connected(id, Err(err(e))),
            };
            if !conns.keep(id, attempt, &db) {
                close_connection(&*db).await;
                return given_up();
            }
            Response::Connected(id, Ok(db.server_info().clone()))
        }
        // Always answered: the app sends no second one before it has the answer.
        Request::Disconnect { conn, up_to } => {
            end_connection(&conns, &sessions, conn, up_to).await;
            Response::Disconnected(conn)
        }
        Request::TestConnection { cfg, from_keychain } => {
            let cfg = match with_keychain_password(&secrets, cfg, from_keychain).await {
                Ok(cfg) => cfg,
                Err(e) => {
                    return Response::TestResult(Err(format!("{e}; type the password to test")));
                }
            };
            let result = match asked(connector.connect(&cfg)).await {
                Ok(c) => {
                    let info = c.server_info().clone();
                    close_connection(&*c).await;
                    Ok(info)
                }
                Err(e) => Err(err(e)),
            };
            Response::TestResult(result)
        }
        Request::SavePassword(id, password) => {
            let said = |e: SecretError| e.to_string();
            match password {
                Some(p) => {
                    let saved = blocking(move || secrets.set(id, &p)).await;
                    Response::PasswordSaved(id, saved.map_err(said))
                }
                None => {
                    let removed = blocking(move || secrets.delete(id)).await;
                    Response::PasswordRemoved(id, removed.map_err(said))
                }
            }
        }
        Request::ListDatabases(id) => {
            let result = asked(async { conns.get(id)?.list_databases().await })
                .await
                .map_err(err);
            Response::Databases(id, result)
        }
        Request::ListTables { conn, database } => {
            let result = asked(async { conns.get(conn)?.list_tables(&database).await })
                .await
                .map_err(err);
            Response::Tables(conn, database, result)
        }
        Request::LoadStructure {
            conn,
            tab,
            database,
            table,
        } => {
            let result = asked(async { conns.get(conn)?.table_structure(&database, &table).await })
                .await
                .map_err(err);
            Response::Structure(tab, result)
        }
        Request::TableProps {
            conn,
            tab,
            database,
            table,
        } => {
            let result =
                asked(async { conns.get(conn)?.table_properties(&database, &table).await })
                    .await
                    .map(Box::new)
                    .map_err(err);
            Response::TableProps(tab, result)
        }
        Request::CountRows {
            conn,
            tab,
            database,
            table,
        } => {
            let result = asked(async { conns.get(conn)?.count_rows(&database, &table).await })
                .await
                .map_err(err);
            Response::RowCount(tab, result)
        }
        Request::Analyse {
            tab,
            number,
            pick,
            dialect,
        } => Response::Analysed {
            tab,
            number,
            found: jobs::analyse(pick, dialect).await,
        },
        Request::Execute {
            conn,
            tab,
            database,
            sql,
            max_rows,
            begin,
            again,
            not_on_new,
            first,
            after,
        } => {
            first.free_on(&bin);
            let mut used = None;
            let at = (conn, tab);
            let run = async {
                let s = session(&conns, &sessions, at, not_on_new.clone(), &mut used).await?;
                let (text, database) = (sql.text(), database.as_deref());
                let sets = if again {
                    s.run_again(text, database, max_rows).await?
                } else {
                    if begin {
                        s.begin().await?;
                    }
                    s.run(text, database, max_rows, &first).await?
                };
                Ok(Results::from(for_app(sets, &bin)))
            };
            let (result, unreachable) = finished(run).await;
            let ok = result.is_ok();
            // The app knew of a transaction on the session that was gone. (What runs
            // again never does so in one.)
            let session_gone = matches!(
                &result,
                Err(DbError::OnlyOnce(OnlyOnce::SessionClosed(_))) if !again && !begin
            );
            let result = match result {
                Ok(results) => Ok(match after {
                    Some(old) => jobs::follow(old, results).await,
                    None => results,
                }),
                Err(e) => {
                    let e = say_closed(e, not_on_new.filter(|_| again));
                    let mut failure = jobs::explain(sql.clone(), e).await;
                    // Nor is it known after a panic.
                    failure.no_answer = unreachable != Some(false);
                    Err(failure)
                }
            };
            // Asked last: explaining takes a while, and the connection can
            // close meanwhile.
            let (lost_session, in_transaction) =
                after_run(&sessions, tab, used.as_ref(), unreachable).await;
            let where_now = session_database(
                &conns,
                &sessions,
                at,
                used.as_ref(),
                database.as_deref(),
                &sql,
                ok,
            );
            let where_now = AssertUnwindSafe(where_now).catch_unwind().await;
            Response::QueryDone {
                tab,
                sql,
                result,
                lost_session: lost_session || session_gone,
                in_transaction,
                session_database: where_now.unwrap_or(Some(SessionDatabase::Unknown)),
            }
        }
        Request::Sort {
            tab,
            generation,
            rows,
            sort,
        } => Response::Sorted {
            tab,
            generation,
            sort,
            rows: jobs::sort(rows, sort).await,
        },
        Request::OneLine {
            tab,
            clause,
            number,
            dialect,
            before,
            text,
        } => Response::OnOneLine {
            tab,
            clause,
            number,
            line: jobs::one_line(dialect, before, text).await,
        },
        Request::MakeText {
            number,
            what,
            label,
        } => Response::TextMade {
            number,
            label,
            text: jobs::make_text(what).await,
        },
        Request::ExportLoaded(export) => {
            Response::ExportedLoaded(jobs::export_loaded(exports, export).await)
        }
        Request::ExportAll {
            conn,
            tab,
            job,
            copy,
            not_on_new,
            keep_session,
        } => {
            let mut used = None;
            let export = async {
                let at = (conn, tab);
                let s = session(&conns, &sessions, at, not_on_new.clone(), &mut used).await?;
                export_all(&*s, &*exports, &job).await
            };
            // The app counts the exports that are out, also for quitting: there
            // is an answer also when the driver panics.
            let ended = job.stop.unless_stopped(finished(export)).await;
            let Some((result, unreachable)) = ended.filter(|_| !job.stop.is_stopped()) else {
                // Its session is no use any more: closing it ends the query, or
                // the question whether it still works.
                if let Some(used) = &used {
                    caught(forget(&sessions, tab, used)).await;
                }
                return Response::Exported {
                    tab,
                    sql: job.sql,
                    copy,
                    result: Err(DbError::Other(STOPPED.into())),
                    lost_session: false,
                    in_transaction: Some(false),
                };
            };
            let (lost_session, in_transaction) =
                after_run(&sessions, tab, used.as_ref(), unreachable).await;
            if let Some(used) = used.filter(|_| !keep_session && !lost_session) {
                caught(forget(&sessions, tab, &used)).await;
            }
            Response::Exported {
                tab,
                sql: job.sql,
                copy,
                result: result.map_err(|e| say_closed(e, not_on_new)),
                lost_session,
                in_transaction,
            }
        }
        Request::EndTransaction { tab, commit } => {
            let s = sessions
                .lock()
                .unwrap()
                .open
                .get(&tab)
                .map(|t| t.session.clone());
            let end = async {
                match &s {
                    Some(s) if commit => s.commit().await,
                    Some(s) => s.rollback().await,
                    None => Err(DbError::Other(
                        "No open transaction: the tab has no session".into(),
                    )),
                }
            };
            let (result, unreachable) = finished(end).await;
            // The server can have committed before it was gone. What it did not
            // commit it rolls back.
            let unknown = commit && unreachable != Some(false);
            let result = result.map_err(err).map_err(if unknown {
                EditError::Unknown
            } else {
                EditError::Failed
            });
            let (lost_session, in_transaction) =
                after_run(&sessions, tab, s.as_ref(), unreachable).await;
            Response::TransactionEnded {
                tab,
                commit,
                result,
                in_transaction,
                lost_session,
            }
        }
        Request::CloseSession(tab) => {
            let closing = {
                let mut map = sessions.lock().unwrap();
                map.closed.insert(tab);
                map.take(|t, _| t == tab)
            };
            caught(close_all(closing)).await;
            Response::SessionClosed(tab)
        }
        Request::SelectTable {
            conn,
            tab,
            database,
            table,
            filter,
            order_by,
            limit,
            mode,
        } => {
            let (sql, result) = match conns.get(conn) {
                Ok(c) => {
                    let dialect = c.server_info().flavor.dialect();
                    let sql = c.select_table_sql(&database, &table, &filter, &order_by, limit);
                    let (sql, allowed) = jobs::read_table_select(dialect, sql, limit, mode).await;
                    let result = match allowed {
                        Ok(()) => {
                            let sets = asked(c.execute(sql.text(), None, limit)).await;
                            sets.map(|sets| Results::from(for_app(sets, &bin)))
                        }
                        Err(e) => Err(DbError::Other(e)),
                    };
                    (sql, result)
                }
                // There is no SQL, so it does not matter whose it is.
                Err(e) => (Script::empty(Dialect::MySql), Err(e)),
            };
            let result = match result {
                Ok(results) => Ok(results),
                Err(e) => Err(jobs::explain(sql.clone(), e).await),
            };
            Response::QueryDone {
                tab,
                sql,
                result,
                lost_session: false,
                in_transaction: None,
                session_database: None,
            }
        }
        Request::FetchRow {
            conn,
            number,
            database,
            table,
            key,
        } => {
            let result = asked(async { conns.get(conn)?.fetch_row(&database, &table, &key).await })
                .await
                .map_err(err);
            Response::RowFetched { number, result }
        }
        Request::ForeignKeys {
            conn,
            round,
            database,
        } => {
            let result = asked(async { conns.get(conn)?.foreign_keys(&database).await })
                .await
                .map_err(err);
            Response::ForeignKeys {
                conn,
                round,
                database,
                result,
            }
        }
        Request::LoadSchema {
            conn,
            round,
            database,
        } => {
            let load = async { load_schema(&*conns.get(conn)?, &database, &bin).await };
            let result = asked(load).await.map_err(err);
            Response::SchemaLoaded {
                conn,
                round,
                database,
                result,
            }
        }
        Request::FetchReferenced {
            conn,
            peek,
            database,
            table,
            key,
        } => {
            let result = asked(async {
                conns
                    .get(conn)?
                    .fetch_referenced(&database, &table, &key, None)
                    .await
            })
            .await
            .map_err(err);
            Response::Referenced(peek, result)
        }
        Request::RowLookup {
            conn,
            tab,
            round,
            lookup,
        } => {
            let answer = row_lookup(&conns, conn, &lookup).await;
            Response::RowLookup {
                conn,
                tab,
                round,
                lookup,
                answer,
            }
        }
        Request::ApplyEdit {
            conn,
            tab,
            number,
            edit,
        } => {
            let result = apply_edit(&conns, conn, &edit).await;
            Response::EditDone {
                conn,
                tab,
                number,
                edit,
                result,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use datadam_core::domain::export::{Format, Options};
    use datadam_core::domain::{Blocked, DriverKind, ServerError, TableColumn, TableKind};
    use datadam_core::ports::IN_TRANSACTION;
    use datadam_core::testing::{
        FakeConnector, FakeDatabase, FakeInstaller, Held, HeldEnd, MemoryExports, MemorySecrets,
        cells_read, script,
    };
    use datadam_core::usecase::row_graph::RowGraph;
    use std::path::Path;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::task::Poll;
    use std::time::Instant;

    /// An installer whose clean-up takes a while, and that refuses to begin
    /// meanwhile.
    #[derive(Default)]
    struct SlowCleanUp {
        inner: FakeInstaller,
        cleaning: AtomicBool,
    }

    impl Installer for SlowCleanUp {
        fn ready(&self) -> Result<(), Blocked> {
            self.inner.ready()
        }
        fn begin(&self, release: &Release) -> Result<PathBuf, UpdateError> {
            if self.cleaning.load(Ordering::SeqCst) {
                return Err(UpdateError::Busy);
            }
            self.inner.begin(release)
        }
        fn stage(&self, release: &Release) -> Result<(), UpdateError> {
            self.inner.stage(release)
        }
        fn staged(&self) -> Option<Version> {
            self.inner.staged()
        }
        fn install(&self) -> Result<Version, UpdateError> {
            self.inner.install()
        }
        fn relaunch(&self) -> Result<(), UpdateError> {
            self.inner.relaunch()
        }
        fn clean_up(&self) {
            self.cleaning.store(true, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(100));
            self.inner.clean_up();
            self.cleaning.store(false, Ordering::SeqCst);
        }
    }

    const SLOW: Duration = Duration::from_millis(300);

    /// Takes `SLOW` for everything, and tells when it has begun and ended.
    #[derive(Default)]
    struct Slow {
        begun: AtomicBool,
        ended: AtomicBool,
    }

    impl Slow {
        fn work(&self) {
            self.begun.store(true, Ordering::SeqCst);
            std::thread::sleep(SLOW);
            self.ended.store(true, Ordering::SeqCst);
        }
    }

    impl ReleaseSource for Slow {
        fn ready(&self) -> Result<(), Blocked> {
            Ok(())
        }
        fn latest(&self) -> Result<Release, UpdateError> {
            self.work();
            Ok(release())
        }
        fn fetch(&self, _: &Release, _: &Path, _: &Progress) -> Result<(), UpdateError> {
            self.work();
            Ok(())
        }
    }

    impl Installer for Slow {
        fn ready(&self) -> Result<(), Blocked> {
            Ok(())
        }
        fn begin(&self, _: &Release) -> Result<PathBuf, UpdateError> {
            Ok(PathBuf::new())
        }
        fn stage(&self, _: &Release) -> Result<(), UpdateError> {
            Ok(())
        }
        fn staged(&self) -> Option<Version> {
            None
        }
        fn install(&self) -> Result<Version, UpdateError> {
            self.work();
            Ok(release().version)
        }
        fn relaunch(&self) -> Result<(), UpdateError> {
            self.work();
            Ok(())
        }
        fn clean_up(&self) {
            self.work();
        }
    }

    /// Runs `req` and drops the runtime meanwhile, as quitting does. Returns
    /// how long that took, and whether the work was done.
    fn quit_during(req: Request) -> (Duration, bool) {
        let slow = Arc::new(Slow::default());
        let worker = Worker::new(Ports {
            releases: slow.clone(),
            installer: slow.clone(),
            ..ports()
        });
        let runtime = tokio::runtime::Runtime::new().unwrap();
        runtime.spawn(worker.run(req));
        while !slow.begun.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(1));
        }
        let quit = Instant::now();
        drop(runtime);
        (quit.elapsed(), slow.ended.load(Ordering::SeqCst))
    }

    /// [`quit_during`] for each request, side by side.
    fn at_once<const N: usize>(
        reqs: [Request; N],
    ) -> impl Iterator<Item = (String, Duration, bool)> {
        let threads = reqs.map(|req| {
            std::thread::spawn(move || {
                let what = format!("{req:?}");
                let (took, done) = quit_during(req);
                (what, took, done)
            })
        });
        threads.into_iter().map(|t| t.join().unwrap())
    }

    #[test]
    fn quitting_does_not_wait_for_the_network() {
        at_once([
            Request::CheckUpdate,
            Request::PrepareUpdate(release(), Arc::default()),
        ])
        .for_each(|(what, took, _)| assert!(took < SLOW / 2, "{what}: {took:?}"));
    }

    #[test]
    fn quitting_waits_for_work_on_the_app_itself() {
        at_once([
            Request::InstallUpdate,
            Request::RelaunchUpdate,
            Request::CleanUpUpdate { staged_too: true },
        ])
        .for_each(|(what, _, done)| assert!(done, "{what} was cut off"));
    }

    fn release() -> Release {
        Release {
            version: "99.0.0".parse().unwrap(),
            platform: "macos-arm64".into(),
            file: "Datadam.zip".into(),
            size: 1,
            sha256: "0".repeat(64),
            notes: String::new(),
        }
    }

    #[tokio::test]
    async fn update_jobs_run_one_after_the_other() {
        let installer = Arc::new(SlowCleanUp::default());
        let worker = Worker::new(Ports {
            installer: installer.clone(),
            ..ports()
        });
        let (_, prepared) = tokio::join!(
            worker.run(Request::CleanUpUpdate { staged_too: true }),
            worker.run(Request::PrepareUpdate(release(), Arc::default())),
        );
        assert!(
            matches!(prepared, Response::UpdatePrepared(Ok(()))),
            "{prepared:?}"
        );
        assert!(installer.staged().is_some(), "the download is still there");
    }

    /// The fakes, with an installer that can update.
    fn ports() -> Ports {
        Ports {
            installer: Arc::new(FakeInstaller::default()),
            ..datadam_core::testing::ports()
        }
    }

    fn worker(db: &Arc<FakeDatabase>) -> (Worker, Arc<FakeConnector>, Arc<MemorySecrets>) {
        let connector = Arc::new(FakeConnector::to(db.clone()));
        let secrets = Arc::new(MemorySecrets::default());
        let worker = Worker::new(Ports {
            connector: connector.clone(),
            secrets: secrets.clone(),
            ..ports()
        });
        (worker, connector, secrets)
    }

    fn connect_with(cfg: &ConnectionConfig, from_keychain: bool, attempt: u64) -> Request {
        Request::Connect {
            cfg: cfg.clone(),
            from_keychain,
            attempt,
        }
    }

    static ATTEMPTS: AtomicU64 = AtomicU64::new(0);

    fn next_attempt() -> u64 {
        ATTEMPTS.fetch_add(1, Ordering::SeqCst) + 1
    }

    /// Ends every attempt so far.
    fn disconnect(conn: ConnId) -> Request {
        let up_to = ATTEMPTS.load(Ordering::SeqCst);
        Request::Disconnect { conn, up_to }
    }

    async fn connect(worker: &Worker, cfg: &ConnectionConfig) {
        let resp = worker.run(connect_with(cfg, false, next_attempt())).await;
        assert!(matches!(resp, Response::Connected(_, Ok(_))), "{resp:?}");
    }

    async fn connected() -> (Arc<FakeDatabase>, Worker, ConnectionConfig) {
        let db = Arc::new(FakeDatabase::default());
        let (worker, _, _) = worker(&db);
        let cfg = ConnectionConfig::new(DriverKind::MariaDb);
        connect(&worker, &cfg).await;
        (db, worker, cfg)
    }

    #[tokio::test]
    async fn connect_takes_the_password_from_the_keychain() {
        let db = Arc::new(FakeDatabase::default());
        let (worker, connector, secrets) = worker(&db);
        let cfg = ConnectionConfig::new(DriverKind::MariaDb);
        secrets.set(cfg.id, "from keychain").unwrap();
        worker.run(connect_with(&cfg, true, 1)).await;
        assert_eq!(
            connector.connects.lock().unwrap()[0].password,
            "from keychain"
        );
    }

    #[tokio::test]
    async fn disconnecting_from_a_dead_server_takes_one_time_limit() {
        let (db, worker, cfg) = connected().await;
        for tab in 1..=3 {
            worker.run(execute(cfg.id, tab, "SELECT 1", false)).await;
        }
        assert_eq!(*db.sessions.lock().unwrap(), 3);
        db.close_hangs.store(true, Ordering::SeqCst);
        let start = Instant::now();
        worker.run(disconnect(cfg.id)).await;
        let took = start.elapsed();
        assert!(took < CLOSE_TIMEOUT * 3 / 2, "{took:?}");
    }

    /// A worker on two servers. The first one is slow with something once a test
    /// holds that: see [`hold`].
    async fn on_two_servers() -> (
        Worker,
        ConnectionConfig,
        Arc<FakeDatabase>,
        Arc<FakeDatabase>,
    ) {
        let [first, second] = [(); 2].map(|()| Arc::new(FakeDatabase::default()));
        let hosts = [
            ("first".into(), first.clone()),
            ("second".into(), second.clone()),
        ];
        let worker = Worker::new(Ports {
            connector: Arc::new(FakeConnector::to_hosts(hosts.into())),
            exports: Arc::new(MemoryExports::default()),
            ..ports()
        });
        let mut cfg = ConnectionConfig::new(DriverKind::MariaDb);
        cfg.host = "first".into();
        connect(&worker, &cfg).await;
        (worker, cfg, first, second)
    }

    async fn move_to_second(worker: &Worker, cfg: &mut ConnectionConfig) {
        worker.run(disconnect(cfg.id)).await;
        cfg.host = "second".into();
        connect(worker, cfg).await;
    }

    /// Holds up the next one of `place`, until the test ends it.
    fn hold(place: &Mutex<Option<Arc<Held>>>) -> Arc<Held> {
        let held = Arc::new(Held::default());
        *place.lock().unwrap() = Some(held.clone());
        held
    }

    async fn reached(place: &Mutex<Option<Arc<Held>>>) {
        while place.lock().unwrap().is_some() {
            tokio::task::yield_now().await;
        }
    }

    fn broken() -> HeldEnd {
        HeldEnd::Fails(DbError::Unreachable("broken pipe".into()))
    }

    fn all_rows(conn: ConnId, job: ExportJob, keep_session: bool) -> Request {
        Request::ExportAll {
            conn,
            tab: 1,
            job,
            copy: None,
            not_on_new: None,
            keep_session,
        }
    }

    /// The transaction there is not the one of the older run.
    #[tokio::test]
    async fn a_run_that_ends_late_leaves_the_newer_session_alone() {
        for how in ["run", "export", "stopped", "commit"] {
            let (worker, mut cfg, first, second) = on_two_servers().await;
            let job = json("t.json");
            let stop = job.stop.clone();
            if how == "commit" {
                worker.run(execute(cfg.id, 1, "UPDATE a", true)).await;
            }
            let older = match how {
                "run" => execute(cfg.id, 1, "SELECT 1", false),
                "commit" => Request::EndTransaction {
                    tab: 1,
                    commit: true,
                },
                _ => all_rows(cfg.id, job, false),
            };
            let held = hold(&first.held);
            let older = tokio::spawn(worker.run(older));
            reached(&first.held).await;
            move_to_second(&worker, &mut cfg).await;
            worker.run(execute(cfg.id, 1, "UPDATE b", true)).await;

            if how == "stopped" {
                stop.stop();
            } else {
                held.end(broken());
            }
            let (lost, open) = match older.await.unwrap() {
                Response::QueryDone {
                    lost_session,
                    in_transaction,
                    ..
                }
                | Response::Exported {
                    lost_session,
                    in_transaction,
                    ..
                }
                | Response::TransactionEnded {
                    lost_session,
                    in_transaction,
                    ..
                } => (lost_session, in_transaction),
                other => panic!("another answer: {other:?}"),
            };
            // Its own session was closed by then.
            assert_eq!((lost, open), (false, Some(false)), "{how}");
            let did = executed(&second);
            assert_eq!(did, ["START TRANSACTION", "UPDATE b"], "{how}");
        }
    }

    /// The question about it is still on its way.
    #[tokio::test]
    async fn a_session_that_is_checked_when_its_export_stops_is_closed() {
        let (worker, cfg, first, _) = on_two_servers().await;
        worker.run(execute(cfg.id, 1, "SELECT 1", false)).await;
        assert!(has_session(&worker, 1));
        let _held = hold(&first.probe_held);
        let job = json("t.json");
        let stop = job.stop.clone();
        let export = tokio::spawn(worker.run(all_rows(cfg.id, job, true)));
        reached(&first.probe_held).await;
        stop.stop();
        export.await.unwrap();
        assert!(!has_session(&worker, 1));
    }

    fn has_session(worker: &Worker, tab: TabId) -> bool {
        worker.0.sessions.lock().unwrap().open.contains_key(&tab)
    }

    /// It waits for its session on the first server when the user goes on to
    /// the second one.
    #[tokio::test]
    async fn a_run_never_goes_on_to_another_server() {
        let (worker, mut cfg, first, second) = on_two_servers().await;
        worker.run(execute(cfg.id, 1, "SELECT 1", false)).await;
        let held = hold(&first.probe_held);
        let older = tokio::spawn(worker.run(execute(cfg.id, 1, "DELETE FROM a", false)));
        reached(&first.probe_held).await;
        move_to_second(&worker, &mut cfg).await;
        held.end(broken());
        let Response::QueryDone { result, .. } = older.await.unwrap() else {
            panic!("another answer");
        };
        assert!(result.is_err());
        assert_eq!(executed(&second).len(), 0);
        let did = executed(&first).join(", ");
        assert!(!did.contains("DELETE"), "{did}");
    }

    /// Whatever the app thinks: no Disconnect came before the second Connect.
    #[tokio::test]
    async fn a_connect_closes_the_sessions_of_the_connection_it_replaces() {
        let (worker, mut cfg, first, second) = on_two_servers().await;
        worker.run(execute(cfg.id, 1, "UPDATE a", true)).await;
        let mut other = ConnectionConfig::new(DriverKind::MariaDb);
        other.id = cfg.id + 1;
        other.host = "first".into();
        connect(&worker, &other).await;
        worker.run(execute(other.id, 2, "UPDATE c", true)).await;
        first.close_hangs.store(true, Ordering::SeqCst);
        cfg.host = "second".into();
        let start = Instant::now();
        connect(&worker, &cfg).await;
        assert!(
            start.elapsed() < CLOSE_TIMEOUT,
            "it waits for the older one"
        );
        assert!(!has_session(&worker, 1));
        assert!(has_session(&worker, 2), "only those of the same connection");
        worker.run(execute(cfg.id, 1, "UPDATE b", false)).await;
        assert_eq!(executed(&second), ["UPDATE b"]);
        let did = executed(&first);
        assert!(!did.contains(&"UPDATE b".to_string()), "{did:?}");
    }

    #[tokio::test]
    async fn names_come_with_the_columns_and_keys_of_their_tables() {
        let db = Arc::new(FakeDatabase::default());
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
            primary: false,
            comment: String::new(),
        };
        let key = ForeignKey {
            name: "fk".into(),
            table: "orders".into(),
            columns: vec!["customer_id".into()],
            ref_database: "shop".into(),
            ref_table: "customers".into(),
            ref_columns: vec!["id".into()],
        };
        *db.schema.lock().unwrap() = Schema::new(
            vec![table("customers"), table("orders")],
            vec![column("customers", "id"), column("orders", "customer_id")],
            vec![key],
        );
        let (worker, _, _) = worker(&db);
        let cfg = ConnectionConfig::new(DriverKind::MariaDb);
        connect(&worker, &cfg).await;
        let ask = Request::LoadSchema {
            conn: cfg.id,
            round: 3,
            database: "shop".into(),
        };
        let Response::SchemaLoaded { round, result, .. } = worker.run(ask).await else {
            panic!("another answer");
        };
        let schema = result.unwrap();
        assert_eq!(round, 3);
        assert_eq!(
            schema.table("orders").unwrap().columns[0].name,
            "customer_id"
        );
        assert_eq!(schema.foreign_keys.len(), 1);
    }

    #[tokio::test]
    async fn requests_before_connecting_fail() {
        let db = Arc::new(FakeDatabase::default());
        let (worker, _, _) = worker(&db);
        let resp = worker.run(Request::ListDatabases(1)).await;
        assert!(matches!(resp, Response::Databases(1, Err(e)) if e == "Not connected"));
    }

    #[tokio::test]
    async fn table_filter_that_starts_a_statement_is_not_sent() {
        let (db, worker, cfg) = connected().await;
        let select = |filter| select_table(cfg.id, filter, ConnectionMode::Normal);
        let resp = worker.run(select("1; DROP TABLE orders")).await;
        assert!(matches!(resp, Response::QueryDone { result: Err(_), .. }));
        assert!(db.executed.lock().unwrap().is_empty());

        let resp = worker.run(select("id = 1")).await;
        assert!(matches!(resp, Response::QueryDone { result: Ok(_), .. }));
        assert_eq!(
            *db.executed.lock().unwrap(),
            ["SELECT * FROM shop.orders WHERE id = 1 LIMIT 10"]
        );
    }

    #[tokio::test]
    async fn a_table_filter_is_read_in_the_servers_dialect() {
        let db = Arc::new(FakeDatabase::with_flavor(DriverKind::Postgres));
        let (worker, _, _) = worker(&db);
        let cfg = ConnectionConfig::new(DriverKind::Postgres);
        connect(&worker, &cfg).await;
        let select = |filter| select_table(cfg.id, filter, ConnectionMode::ReadOnly);
        // MySQL reads one long string here, PostgreSQL a DROP TABLE.
        let resp = worker.run(select(r"a = 'x\'; DROP TABLE t; --'")).await;
        assert!(matches!(resp, Response::QueryDone { result: Err(_), .. }));
        // MySQL sees no write in this one.
        let resp = worker.run(select("nextval('s') > 0")).await;
        assert!(matches!(resp, Response::QueryDone { result: Err(_), .. }));
        assert!(executed(&db).is_empty());

        let resp = worker.run(select("a = $$;$$")).await;
        assert!(matches!(resp, Response::QueryDone { result: Ok(_), .. }));
    }

    #[tokio::test]
    async fn an_empty_password_is_saved_as_one() {
        let db = Arc::new(FakeDatabase::default());
        let (worker, _, secrets) = worker(&db);
        secrets.set(7, "old").unwrap();
        let resp = worker
            .run(Request::SavePassword(7, Some(String::new())))
            .await;
        assert!(
            matches!(resp, Response::PasswordSaved(7, Ok(()))),
            "{resp:?}"
        );
        assert_eq!(secrets.get(7).unwrap().as_deref(), Some(""));
        let resp = worker.run(Request::SavePassword(7, None)).await;
        assert!(
            matches!(resp, Response::PasswordRemoved(7, Ok(()))),
            "{resp:?}"
        );
        assert_eq!(secrets.get(7).unwrap(), None);
    }

    #[tokio::test]
    async fn connecting_without_a_saved_password_needs_one() {
        let db = Arc::new(FakeDatabase::default());
        let (worker, connector, secrets) = worker(&db);
        let cfg = ConnectionConfig::new(DriverKind::MariaDb);
        let connect = || connect_with(&cfg, true, next_attempt());
        let resp = worker.run(connect()).await;
        assert!(
            matches!(resp, Response::NeedPassword(id, NoPassword::NotFound) if id == cfg.id),
            "{resp:?}"
        );
        assert!(connector.connects.lock().unwrap().is_empty());

        // Known to be empty is something else.
        secrets.set(cfg.id, "").unwrap();
        let resp = worker.run(connect()).await;
        assert!(matches!(resp, Response::Connected(_, Ok(_))), "{resp:?}");
    }

    fn execute(conn: ConnId, tab: TabId, sql: &str, begin: bool) -> Request {
        Request::Execute {
            conn,
            tab,
            database: None,
            sql: script(Dialect::MySql, sql),
            max_rows: 10,
            begin,
            again: false,
            not_on_new: None,
            first: Arc::default(),
            after: None,
        }
    }

    fn executed(db: &FakeDatabase) -> Vec<String> {
        db.executed.lock().unwrap().clone()
    }

    #[tokio::test]
    async fn a_tab_keeps_its_session_between_runs() {
        let (db, worker, cfg) = connected().await;
        worker.run(execute(cfg.id, 1, "SELECT 1", false)).await;
        worker.run(execute(cfg.id, 1, "SELECT 2", false)).await;
        assert_eq!(*db.sessions.lock().unwrap(), 1);
        worker.run(execute(cfg.id, 2, "SELECT 3", false)).await;
        assert_eq!(*db.sessions.lock().unwrap(), 2);
        assert_eq!(executed(&db), ["SELECT 1", "SELECT 2", "SELECT 3"]);
    }

    #[tokio::test]
    async fn begin_starts_a_transaction_before_the_sql() {
        let (db, worker, cfg) = connected().await;
        let resp = worker
            .run(execute(cfg.id, 1, "DELETE FROM t WHERE id = 1", true))
            .await;
        assert!(matches!(
            resp,
            Response::QueryDone {
                result: Ok(_),
                lost_session: false,
                ..
            }
        ));
        assert_eq!(
            executed(&db),
            ["START TRANSACTION", "DELETE FROM t WHERE id = 1"]
        );
    }

    #[tokio::test]
    async fn commit_and_rollback_end_the_tab_transaction() {
        let (db, worker, cfg) = connected().await;
        worker
            .run(execute(cfg.id, 1, "DELETE FROM t WHERE id = 1", true))
            .await;
        let resp = worker
            .run(Request::EndTransaction {
                tab: 1,
                commit: true,
            })
            .await;
        assert!(matches!(
            resp,
            Response::TransactionEnded {
                tab: 1,
                commit: true,
                result: Ok(()),
                ..
            }
        ));
        worker
            .run(Request::EndTransaction {
                tab: 1,
                commit: false,
            })
            .await;
        assert_eq!(executed(&db)[2..], ["COMMIT", "ROLLBACK"]);
    }

    #[tokio::test]
    async fn ending_a_transaction_without_a_session_fails() {
        let db = Arc::new(FakeDatabase::default());
        let (worker, _, _) = worker(&db);
        let resp = worker
            .run(Request::EndTransaction {
                tab: 9,
                commit: true,
            })
            .await;
        assert!(matches!(
            resp,
            Response::TransactionEnded {
                result: Err(_),
                in_transaction: Some(false),
                ..
            }
        ));
    }

    #[tokio::test]
    async fn closing_a_session_rolls_back_and_frees_it() {
        let (db, worker, cfg) = connected().await;
        worker.run(execute(cfg.id, 1, "SELECT 1", false)).await;
        worker.run(Request::CloseSession(1)).await;
        assert_eq!(executed(&db).last().unwrap(), "CLOSE");
        // A closed tab never runs again: a late run opens nothing.
        let resp = worker.run(execute(cfg.id, 1, "SELECT 2", false)).await;
        assert!(matches!(resp, Response::QueryDone { result: Err(_), .. }));
        assert_eq!(*db.sessions.lock().unwrap(), 1);
    }

    #[tokio::test]
    async fn a_run_for_a_tab_closed_before_it_ran_opens_no_session() {
        let (db, worker, cfg) = connected().await;
        worker.run(Request::CloseSession(5)).await;
        let resp = worker
            .run(execute(cfg.id, 5, "UPDATE t SET a = 1 WHERE id = 1", true))
            .await;
        assert!(matches!(
            resp,
            Response::QueryDone {
                result: Err(_),
                in_transaction: Some(false),
                ..
            }
        ));
        assert_eq!(*db.sessions.lock().unwrap(), 0);
        assert!(executed(&db).is_empty());
    }

    #[tokio::test]
    async fn runs_and_endings_report_the_servers_transaction_state() {
        let (_, worker, cfg) = connected().await;
        let resp = worker
            .run(execute(cfg.id, 1, "DELETE FROM t WHERE id = 1", true))
            .await;
        assert!(matches!(
            resp,
            Response::QueryDone {
                in_transaction: Some(true),
                ..
            }
        ));
        let resp = worker
            .run(Request::EndTransaction {
                tab: 1,
                commit: true,
            })
            .await;
        assert!(matches!(
            resp,
            Response::TransactionEnded {
                result: Ok(()),
                in_transaction: Some(false),
                ..
            }
        ));
    }

    #[tokio::test]
    async fn a_session_that_fails_to_open_leaves_no_transaction() {
        let (db, worker, cfg) = connected().await;
        *db.open_error.lock().unwrap() = Some(DbError::Query("Too many connections".into()));
        let resp = worker
            .run(execute(cfg.id, 1, "DELETE FROM t WHERE id = 1", true))
            .await;
        assert!(matches!(
            resp,
            Response::QueryDone {
                result: Err(_),
                lost_session: false,
                in_transaction: Some(false),
                ..
            }
        ));
    }

    #[tokio::test]
    async fn an_idle_session_that_went_stale_is_reopened_quietly() {
        let (db, worker, cfg) = connected().await;
        worker.run(execute(cfg.id, 1, "SELECT 1", false)).await;
        // The server dropped the idle connection (wait_timeout).
        *db.probe_error.lock().unwrap() = Some(DbError::Unreachable("gone".into()));
        let resp = worker.run(execute(cfg.id, 1, "SELECT 2", false)).await;
        assert!(
            matches!(
                resp,
                Response::QueryDone {
                    result: Ok(_),
                    lost_session: false,
                    ..
                }
            ),
            "{resp:?}"
        );
        assert_eq!(*db.sessions.lock().unwrap(), 2);
    }

    /// Asks for more rows of a query and for all of them, on the session that
    /// it ran on or not at all.
    fn again(conn: ConnId, not_on_new: Option<&str>) -> [Request; 2] {
        let mut more = execute(conn, 1, "SELECT 1", false);
        if let Request::Execute {
            again,
            not_on_new: reason,
            ..
        } = &mut more
        {
            *again = true;
            *reason = not_on_new.map(Into::into);
        }
        let all = Request::ExportAll {
            conn,
            tab: 1,
            job: json("t.json"),
            copy: None,
            not_on_new: not_on_new.map(Into::into),
            keep_session: true,
        };
        [more, all]
    }

    /// What the worker made this of.
    fn error_of(failure: &Failure) -> DbError {
        match &failure.only_once {
            Some(why) => DbError::OnlyOnce(why.clone()),
            None => DbError::Other(failure.said.to_string()),
        }
    }

    /// The error of a run, and whether the session was lost.
    fn outcome(response: Response) -> (Option<DbError>, bool) {
        match response {
            Response::QueryDone {
                result,
                lost_session,
                ..
            } => (result.err().map(|f| error_of(&f)), lost_session),
            Response::Exported {
                result,
                lost_session,
                ..
            } => (result.err(), lost_session),
            other => panic!("another answer: {other:?}"),
        }
    }

    #[tokio::test]
    async fn a_query_runs_again_as_a_second_time_and_not_in_a_transaction() {
        let (db, worker, cfg) = connected().await;
        worker.run(execute(cfg.id, 1, "SELECT 1", false)).await;
        for request in again(cfg.id, Some("closed")) {
            assert_eq!(outcome(worker.run(request).await), (None, false));
        }
        let ran = ["SELECT 1", "again: SELECT 1", "again: SELECT 1"];
        assert_eq!(*db.executed.lock().unwrap(), ran);

        // The app does not know of it, but the server does.
        *db.in_transaction.lock().unwrap() = true;
        for request in again(cfg.id, Some("closed")) {
            let (error, _) = outcome(worker.run(request).await);
            assert_eq!(error, Some(DbError::Other(IN_TRANSACTION.into())));
        }
        assert_eq!(*db.executed.lock().unwrap(), ran);
    }

    #[tokio::test]
    async fn a_query_does_not_run_again_on_another_session() {
        let gone = || Some(DbError::Unreachable("broken pipe".into()));
        for i in 0..2 {
            for lost_while_running in [false, true] {
                let db = Arc::new(FakeDatabase::default());
                let (worker, _, _) = worker(&db);
                let cfg = ConnectionConfig::new(DriverKind::Postgres);
                connect(&worker, &cfg).await;
                worker.run(execute(cfg.id, 1, "SELECT 1", false)).await;
                if lost_while_running {
                    *db.session_error.lock().unwrap() = gone();
                } else {
                    *db.probe_error.lock().unwrap() = gone();
                }
                // The second time there is no session at all.
                for lost in [lost_while_running, false] {
                    let request = again(cfg.id, Some("closed")).into_iter().nth(i).unwrap();
                    let (error, lost_session) = outcome(worker.run(request).await);
                    let closed = OnlyOnce::SessionClosed("closed".into());
                    assert_eq!(error, Some(DbError::OnlyOnce(closed)));
                    assert_eq!(lost_session, lost);
                }
                assert_eq!(*db.sessions.lock().unwrap(), 1);
                let ran = db.executed.lock().unwrap();
                assert!(!ran.iter().any(|sql| sql.starts_with("again")), "{ran:?}");
            }
        }
    }

    #[tokio::test]
    async fn disconnecting_closes_the_sessions_of_that_connection() {
        let (db, worker, cfg) = connected().await;
        worker.run(execute(cfg.id, 1, "SELECT 1", false)).await;
        worker.run(disconnect(cfg.id)).await;
        assert_eq!(executed(&db).last().unwrap(), "CLOSE");
    }

    #[tokio::test]
    async fn a_lost_session_is_reported_and_replaced() {
        let (db, worker, cfg) = connected().await;
        worker.run(execute(cfg.id, 1, "SELECT 1", false)).await;
        *db.session_error.lock().unwrap() = Some(DbError::Unreachable("gone".into()));
        let resp = worker.run(execute(cfg.id, 1, "SELECT 2", false)).await;
        assert!(matches!(
            resp,
            Response::QueryDone {
                result: Err(_),
                lost_session: true,
                ..
            }
        ));
        worker.run(execute(cfg.id, 1, "SELECT 3", false)).await;
        assert_eq!(*db.sessions.lock().unwrap(), 2);
    }

    /// Asks something on the session of tab 1 that ends only after the tab has a
    /// session on a new connection, with a transaction. Gives the late answer, and
    /// what the new server ran, one more change included.
    async fn outlived(
        ask: impl FnOnce(ConnId) -> Request,
        end: HeldEnd,
    ) -> (Response, Vec<String>) {
        let [old, new] = [(); 2].map(|()| Arc::new(FakeDatabase::default()));
        let (worker, connector, _) = worker(&old);
        let cfg = ConnectionConfig::new(DriverKind::MariaDb);
        connect(&worker, &cfg).await;
        worker.run(execute(cfg.id, 1, "SELECT 1", false)).await;
        let held = Arc::new(Held::default());
        *old.held.lock().unwrap() = Some(held.clone());
        let late = tokio::spawn(worker.run(ask(cfg.id)));
        while old.held.lock().unwrap().is_some() {
            tokio::task::yield_now().await;
        }
        worker.run(disconnect(cfg.id)).await;
        connector.switch(Some(new.clone()));
        connect(&worker, &cfg).await;
        let insert = |sql, begin| worker.run(execute(cfg.id, 1, sql, begin));
        insert("INSERT INTO t VALUES ('a')", true).await;
        held.end(end);
        let late = late.await.unwrap();
        insert("INSERT INTO t VALUES ('b')", false).await;
        assert_eq!(*new.sessions.lock().unwrap(), 1, "{late:?}");
        let ran = executed(&new);
        (late, ran)
    }

    /// Whatever it was, and however it ends: the session of the tab is another one
    /// by now, and so is the transaction.
    #[tokio::test]
    async fn what_ends_late_leaves_the_new_session_of_the_tab_alone() {
        for end in [
            HeldEnd::Fails(DbError::Unreachable("broken pipe".into())),
            HeldEnd::Panics,
            HeldEnd::Runs,
        ] {
            let asks: [fn(ConnId) -> Request; 5] = [
                |conn| execute(conn, 1, "SELECT 2", false),
                |conn| again(conn, None).into_iter().next().unwrap(),
                |conn| again(conn, None).into_iter().nth(1).unwrap(),
                |_| Request::EndTransaction {
                    tab: 1,
                    commit: true,
                },
                |_| Request::EndTransaction {
                    tab: 1,
                    commit: false,
                },
            ];
            for (i, ask) in asks.into_iter().enumerate() {
                let (late, ran) = outlived(ask, end.clone()).await;
                let expected = [
                    "START TRANSACTION",
                    "INSERT INTO t VALUES ('a')",
                    "INSERT INTO t VALUES ('b')",
                ];
                assert_eq!(ran, expected, "{i}, {end:?}");
                let (Response::QueryDone {
                    lost_session,
                    in_transaction,
                    ..
                }
                | Response::Exported {
                    lost_session,
                    in_transaction,
                    ..
                }
                | Response::TransactionEnded {
                    lost_session,
                    in_transaction,
                    ..
                }) = &late
                else {
                    panic!("another answer: {late:?}");
                };
                // Its own session was closed by then.
                assert_eq!(
                    (*lost_session, *in_transaction),
                    (false, Some(false)),
                    "{i}, {end:?}"
                );
                if let Response::QueryDone {
                    session_database, ..
                } = &late
                {
                    assert_eq!(*session_database, None, "{i}, {end:?}");
                }
            }
        }
    }

    /// The connection ends while a run still asks whether its session is there. It
    /// does not go on with the next connection.
    #[tokio::test]
    async fn a_run_does_not_begin_on_a_later_connection() {
        for end in [
            HeldEnd::Runs,
            HeldEnd::Fails(DbError::Unreachable("broken pipe".into())),
        ] {
            for has_session in [true, false] {
                let [old, new] = [(); 2].map(|()| Arc::new(FakeDatabase::default()));
                let (worker, connector, _) = worker(&old);
                let cfg = ConnectionConfig::new(DriverKind::MariaDb);
                connect(&worker, &cfg).await;
                worker.run(execute(cfg.id, 1, "SELECT 1", false)).await;
                let held = Arc::new(Held::default());
                *old.probe_held.lock().unwrap() = Some(held.clone());
                let late = execute(cfg.id, 1, "DELETE FROM t WHERE id = 1", false);
                let late = tokio::spawn(worker.run(late));
                while old.probe_held.lock().unwrap().is_some() {
                    tokio::task::yield_now().await;
                }
                worker.run(disconnect(cfg.id)).await;
                connector.switch(Some(new.clone()));
                connect(&worker, &cfg).await;
                if has_session {
                    worker.run(execute(cfg.id, 1, "SELECT 2", true)).await;
                }
                held.end(end.clone());
                let (error, lost) = outcome(late.await.unwrap());
                let what = format!("{end:?}, {has_session}");
                assert!(error.is_some() && !lost, "{what}");
                let ran_on_old = executed(&old).into_iter().filter(|sql| sql != "CLOSE");
                assert_eq!(ran_on_old.collect::<Vec<_>>(), ["SELECT 1"], "{what}");
                let expected: &[&str] = match has_session {
                    true => &["START TRANSACTION", "SELECT 2"],
                    false => &[],
                };
                assert_eq!(executed(&new), expected, "{what}");
            }
        }
    }

    fn json(path: &str) -> ExportJob {
        ExportJob {
            sql: script(Dialect::MySql, "SELECT 1"),
            database: None,
            format: Format::Json,
            options: Options {
                header: true,
                null: "",
                table: String::new(),
                dialect: Dialect::MySql,
            },
            path: Some(path.into()),
            line_break: true,
            written: Arc::default(),
            stop: Arc::default(),
        }
    }

    #[tokio::test]
    async fn asking_for_more_says_whether_the_rows_go_on() {
        let rows = |values: &[&str]| -> Rows {
            let row = |v: &&str| vec![Cell::Text((*v).into())];
            values.iter().map(row).collect::<Vec<_>>().into()
        };
        let mut db = FakeDatabase::default();
        db.result.rows = rows(&["1", "2", "3"]);
        let (worker, _, _) = worker(&Arc::new(db));
        let cfg = ConnectionConfig::new(DriverKind::MariaDb);
        connect(&worker, &cfg).await;
        for (old, expect) in [
            (None, true),
            (Some(rows(&["1", "2"])), true),
            (Some(rows(&["2", "1"])), false),
        ] {
            let mut request = execute(cfg.id, 1, "SELECT 1", false);
            if let Request::Execute { after, .. } = &mut request {
                *after = old;
            }
            let Response::QueryDone { result, .. } = worker.run(request).await else {
                panic!("another answer");
            };
            assert_eq!(result.unwrap().goes_on, expect);
        }
    }

    fn select_table(conn: ConnId, filter: &str, mode: ConnectionMode) -> Request {
        Request::SelectTable {
            conn,
            tab: 1,
            database: "shop".into(),
            table: "orders".into(),
            filter: filter.into(),
            order_by: String::new(),
            limit: 10,
            mode,
        }
    }

    #[tokio::test]
    async fn rows_come_with_their_widest_values() {
        let cfg = ConnectionConfig::new(DriverKind::MariaDb);
        let table = select_table(cfg.id, "", ConnectionMode::Normal);
        for request in [execute(cfg.id, 1, "SELECT 1", false), table] {
            let what = format!("{request:?}");
            // New rows for each: they would remember it.
            let mut db = FakeDatabase::default();
            db.result.rows = vec![vec![Cell::Text("four".into())]; 3].into();
            let (worker, _, _) = worker(&Arc::new(db));
            connect(&worker, &cfg).await;
            let Response::QueryDone { result, .. } = worker.run(request).await else {
                panic!("another answer to {what}");
            };
            let sets = result.unwrap().sets;
            let before = cells_read();
            assert_eq!(sets[0].rows.widest(), [4], "{what}");
            assert_eq!(cells_read(), before, "worked out again after {what}");
        }
    }

    #[tokio::test]
    async fn what_the_app_gets_is_freed_on_the_other_thread() {
        let cfg = ConnectionConfig::new(DriverKind::MariaDb);
        let table = select_table(cfg.id, "", ConnectionMode::Normal);
        let names = Request::LoadSchema {
            conn: cfg.id,
            round: 1,
            database: "shop".into(),
        };
        for request in [execute(cfg.id, 1, "SELECT 1", false), table, names] {
            let what = format!("{request:?}");
            let (mut worker, connector, _) = worker(&Arc::new(FakeDatabase::default()));
            let (bin, freed) = Bin::new();
            worker.0.bin = bin;
            connect(&worker, &cfg).await;
            let answer = worker.run(request).await;
            // The fake database has the same rows.
            drop((worker, connector));
            assert!(freed.try_recv().is_err(), "{what}");
            drop(answer);
            assert_eq!(freed.iter().count(), 1, "{what}");
        }
    }

    #[tokio::test]
    async fn a_refused_run_comes_back_explained() {
        let (db, worker, cfg) = connected().await;
        let message = "You have an error in your SQL syntax near 'FORM t' at line 1";
        *db.session_error.lock().unwrap() = Some(DbError::Query(ServerError {
            code: Some("1064".into()),
            ..message.into()
        }));
        let resp = worker
            .run(execute(cfg.id, 1, "SELECT * FORM t", false))
            .await;
        let Response::QueryDone {
            sql,
            result: Err(failure),
            ..
        } = resp
        else {
            panic!("another answer");
        };
        // The text is shared, not copied.
        assert!(Arc::ptr_eq(&failure.sql, &sql));
        assert_eq!(failure.explained.title, "Syntax error");
        let marked = failure.lines.iter().flatten().filter(|p| p.marked);
        let marked: Vec<&str> = marked.map(|p| p.text.as_str()).collect();
        assert_eq!(marked, ["FORM"]);
    }

    /// Explaining an error takes a while for a long script, and the user can
    /// disconnect meanwhile.
    #[tokio::test]
    async fn a_disconnect_during_the_explaining_leaves_no_session_to_tell_of() {
        for reconnect in [false, true] {
            let (db, worker, cfg) = connected().await;
            worker.run(execute(cfg.id, 1, "BEGIN", false)).await;
            *db.session_error.lock().unwrap() = Some(DbError::Query("no".into()));
            let long = "SELECT 1; ".repeat(100_000);
            let mut run = std::pin::pin!(worker.run(execute(cfg.id, 1, &long, false)));
            let first = std::future::poll_fn(|cx| Poll::Ready(run.as_mut().poll(cx))).await;
            assert!(first.is_pending(), "it explains");
            worker.run(disconnect(cfg.id)).await;
            if reconnect {
                connect(&worker, &cfg).await;
            }
            let Response::QueryDone {
                result: Err(_),
                in_transaction,
                session_database,
                ..
            } = run.await
            else {
                panic!("another answer");
            };
            assert_eq!(in_transaction, Some(false), "{reconnect}");
            assert_eq!(session_database, Some(SessionDatabase::FromSettings));
        }
    }

    #[tokio::test]
    async fn a_session_that_panics_after_an_export_still_gives_an_answer() {
        for (probe, close) in [(true, false), (false, true), (true, true)] {
            let db = Arc::new(FakeDatabase::default());
            let exports = Arc::new(MemoryExports::default());
            let (bad, good): (Arc<dyn ExportFiles>, Arc<dyn ExportFiles>) =
                (Arc::new(Panicking), exports.clone());
            let worker = Worker::new(Ports {
                connector: Arc::new(FakeConnector::to(db.clone())),
                // Closing only comes up after a panic or a lost session.
                exports: if probe { good } else { bad },
                ..ports()
            });
            let cfg = ConnectionConfig::new(DriverKind::MariaDb);
            connect(&worker, &cfg).await;
            db.probe_panics.store(probe, Ordering::SeqCst);
            db.close_panics.store(close, Ordering::SeqCst);
            let Response::Exported {
                result,
                lost_session,
                in_transaction,
                ..
            } = worker.run(export_all_of(cfg.id)).await
            else {
                panic!("another answer");
            };
            // What was written is said, also when asking about the session fails.
            assert_eq!(result.is_ok(), probe, "{probe} {close}");
            assert!(lost_session);
            assert_eq!(in_transaction, Some(false));
        }
    }

    #[tokio::test]
    async fn a_session_that_panics_on_close_still_answers_the_disconnect() {
        let db = Arc::new(FakeDatabase::default());
        let worker = Worker::new(Ports {
            connector: Arc::new(FakeConnector::to(db.clone())),
            exports: Arc::new(MemoryExports::default()),
            ..ports()
        });
        let cfg = ConnectionConfig::new(DriverKind::MariaDb);
        connect(&worker, &cfg).await;
        // Leaves a session open on the tab.
        worker.run(export_all_of(cfg.id)).await;
        db.close_panics.store(true, Ordering::SeqCst);
        let answer = worker.run(disconnect(cfg.id)).await;
        assert!(matches!(answer, Response::Disconnected(_)));
    }

    fn export_all_of(conn: ConnId) -> Request {
        let job = ExportJob {
            sql: script(Dialect::MySql, "SELECT 1"),
            database: None,
            format: Format::Csv,
            options: Options {
                header: true,
                null: "",
                table: String::new(),
                dialect: Dialect::MySql,
            },
            path: Some("t.csv".into()),
            line_break: true,
            written: Arc::default(),
            stop: Arc::default(),
        };
        Request::ExportAll {
            conn,
            tab: 1,
            job,
            copy: None,
            not_on_new: None,
            keep_session: true,
        }
    }

    /// Export files that panic, as a bug would.
    struct Panicking;

    impl ExportFiles for Panicking {
        fn create(
            &self,
            _: &Path,
        ) -> Result<Box<dyn datadam_core::ports::ExportFile>, datadam_core::error::ExportError>
        {
            panic!("on purpose")
        }
    }

    /// The app counts the exports that are out, and quitting waits for them.
    #[tokio::test]
    async fn an_export_of_all_rows_that_panics_gives_an_answer() {
        let db = Arc::new(FakeDatabase::default());
        let worker = Worker::new(Ports {
            connector: Arc::new(FakeConnector::to(db.clone())),
            exports: Arc::new(Panicking),
            ..ports()
        });
        let cfg = ConnectionConfig::new(DriverKind::MariaDb);
        connect(&worker, &cfg).await;
        let Response::Exported {
            result,
            lost_session,
            in_transaction,
            ..
        } = worker.run(export_all_of(cfg.id)).await
        else {
            panic!("another answer");
        };
        let wrong = DbError::Other("Something went wrong in Datadam".into());
        assert_eq!(result.unwrap_err(), wrong);
        // The session may be halfway through reading, so it is closed.
        assert!(lost_session);
        assert_eq!(in_transaction, Some(false));
        assert_eq!(executed(&db).last().unwrap(), "CLOSE");
    }

    #[tokio::test]
    async fn an_export_goes_where_the_ports_say() {
        let db = Arc::new(FakeDatabase::default());
        let exports = Arc::new(MemoryExports::default());
        let worker = Worker::new(Ports {
            connector: Arc::new(FakeConnector::to(db)),
            exports: exports.clone(),
            ..ports()
        });
        let cfg = ConnectionConfig::new(DriverKind::MariaDb);
        connect(&worker, &cfg).await;
        let path = std::path::PathBuf::from("t.json");
        let job = json("t.json");
        let request = all_rows(cfg.id, job, false);
        let Response::Exported { result, .. } = worker.run(request).await else {
            panic!("another answer");
        };
        assert_eq!(result.unwrap().path.as_ref(), Some(&path));
        assert!(!has_session(&worker, 1));
        assert_eq!(exports.saved.lock().unwrap()[&path], "[]\n");
    }

    /// With the tab still there, as after a Disconnect, and for a table too.
    #[tokio::test]
    async fn a_stopped_export_ends_at_once_and_closes_its_session() {
        for keep_session in [true, false] {
            let db = Arc::new(FakeDatabase::default());
            db.reading_hangs.store(true, Ordering::SeqCst);
            let exports = Arc::new(MemoryExports::default());
            let worker = Worker::new(Ports {
                connector: Arc::new(FakeConnector::to(db.clone())),
                exports: exports.clone(),
                ..ports()
            });
            let cfg = ConnectionConfig::new(DriverKind::MariaDb);
            connect(&worker, &cfg).await;
            let job = json("t.json");
            let stop = job.stop.clone();
            let export = tokio::spawn(worker.run(all_rows(cfg.id, job, keep_session)));
            while !executed(&db).iter().any(|sql| sql.starts_with("again")) {
                tokio::task::yield_now().await;
            }
            assert!(stop.stop());
            let answer = tokio::time::timeout(Duration::from_secs(1), export).await;
            let (error, lost) = outcome(answer.expect("at once").unwrap());
            assert_eq!(error, Some(DbError::Other(STOPPED.into())));
            assert!(!lost, "nobody has to hear that a session was lost");
            assert_eq!(executed(&db).last().unwrap(), "CLOSE");
            assert!(!has_session(&worker, 1));
            assert!(exports.saved.lock().unwrap().is_empty());
        }
    }

    /// The tab was closed while it was on its way here.
    #[tokio::test]
    async fn an_export_that_was_stopped_already_does_not_begin() {
        let (db, worker, cfg) = connected().await;
        let mut job = json("t.json");
        job.path = None;
        job.stop.stop();
        let (error, _) = outcome(worker.run(all_rows(cfg.id, job, true)).await);
        assert_eq!(error, Some(DbError::Other(STOPPED.into())));
        assert!(!has_session(&worker, 1));
        assert!(executed(&db).is_empty(), "it did not even begin");
    }

    /// Gives each connect the next database, when the test lets it.
    struct Gated {
        connects: Mutex<Vec<(Arc<FakeDatabase>, tokio::sync::oneshot::Receiver<()>)>>,
        begun: Mutex<usize>,
    }

    #[async_trait::async_trait]
    impl Connector for Gated {
        async fn connect(&self, _: &ConnectionConfig) -> Result<Arc<dyn Database>, DbError> {
            *self.begun.lock().unwrap() += 1;
            let (db, gate) = self.connects.lock().unwrap().remove(0);
            let _ = gate.await;
            Ok(db)
        }
    }

    /// Two connects to a server each, that both wait.
    struct TwoConnects {
        worker: Worker,
        connector: Arc<Gated>,
        cfg: ConnectionConfig,
        old: Arc<FakeDatabase>,
        new: Arc<FakeDatabase>,
        /// To let the old and the new one go on.
        go: [Option<tokio::sync::oneshot::Sender<()>>; 2],
    }

    impl TwoConnects {
        fn new() -> Self {
            let [old, new] = [(); 2].map(|()| Arc::new(FakeDatabase::default()));
            let (go_old, old_gate) = tokio::sync::oneshot::channel();
            let (go_new, new_gate) = tokio::sync::oneshot::channel();
            let connects = vec![(old.clone(), old_gate), (new.clone(), new_gate)];
            let connector = Arc::new(Gated {
                connects: Mutex::new(connects),
                begun: Mutex::default(),
            });
            Self {
                worker: Worker::new(Ports {
                    connector: connector.clone(),
                    ..ports()
                }),
                connector,
                cfg: ConnectionConfig::new(DriverKind::MariaDb),
                old,
                new,
                go: [Some(go_old), Some(go_new)],
            }
        }

        /// Starts a connect, up to where it waits for the server.
        async fn start(&self, attempt: u64) -> tokio::task::JoinHandle<Response> {
            let before = *self.connector.begun.lock().unwrap();
            let request = connect_with(&self.cfg, false, attempt);
            let connect = tokio::spawn(self.worker.run(request));
            while *self.connector.begun.lock().unwrap() == before {
                tokio::task::yield_now().await;
            }
            connect
        }

        async fn end(&self, up_to: u64) {
            let conn = self.cfg.id;
            self.worker.run(Request::Disconnect { conn, up_to }).await;
        }

        /// Runs SQL on the connection there is, and says which server got it.
        async fn reaches(&self, tab: TabId) -> Option<&str> {
            let sql = format!("SELECT {tab}");
            self.worker
                .run(execute(self.cfg.id, tab, &sql, false))
                .await;
            match (
                executed(&self.old).contains(&sql),
                executed(&self.new).contains(&sql),
            ) {
                (true, false) => Some("old"),
                (false, true) => Some("new"),
                (false, false) => None,
                (true, true) => panic!("both"),
            }
        }
    }

    fn closed(db: &FakeDatabase) -> bool {
        db.closed.load(Ordering::SeqCst) > 0
    }

    #[tokio::test]
    async fn an_older_connect_does_not_replace_a_newer_connection() {
        let mut two = TwoConnects::new();
        let old = two.start(1).await;
        let new = two.start(2).await;
        two.go[1].take().unwrap().send(()).unwrap();
        assert!(matches!(new.await.unwrap(), Response::Connected(_, Ok(_))));
        two.go[0].take().unwrap().send(()).unwrap();
        let answer = old.await.unwrap();
        assert_eq!(two.reaches(1).await, Some("new"), "{answer:?}");
        assert!(matches!(answer, Response::Connected(_, Err(_))));
        assert!(closed(&two.old) && !closed(&two.new));
    }

    #[tokio::test]
    async fn an_older_connect_is_closed_also_when_the_newer_one_is_still_out() {
        let mut two = TwoConnects::new();
        let old = two.start(1).await;
        let new = two.start(2).await;
        two.go[0].take().unwrap().send(()).unwrap();
        assert!(matches!(old.await.unwrap(), Response::Connected(_, Err(_))));
        assert_eq!(two.reaches(1).await, None);
        assert!(closed(&two.old));
        two.go[1].take().unwrap().send(()).unwrap();
        assert!(matches!(new.await.unwrap(), Response::Connected(_, Ok(_))));
        assert_eq!(two.reaches(2).await, Some("new"));
    }

    #[tokio::test]
    async fn a_newer_connect_closes_the_connection_there_is() {
        let mut two = TwoConnects::new();
        two.go.iter_mut().for_each(|go| drop(go.take()));
        two.start(1).await.await.unwrap();
        assert_eq!(two.reaches(1).await, Some("old"));
        two.start(2).await.await.unwrap();
        assert!(closed(&two.old));
        assert_eq!(executed(&two.old).last().unwrap(), "CLOSE");
        // The tab gets a session on the new one.
        two.worker
            .run(execute(two.cfg.id, 1, "SELECT 5", false))
            .await;
        assert_eq!(executed(&two.new), ["SELECT 5"]);
    }

    #[tokio::test]
    async fn a_disconnect_ends_a_connect_that_is_still_out() {
        let mut two = TwoConnects::new();
        let old = two.start(1).await;
        two.end(1).await;
        two.go[0].take().unwrap().send(()).unwrap();
        assert!(matches!(old.await.unwrap(), Response::Connected(_, Err(_))));
        assert!(closed(&two.old));
        assert_eq!(two.reaches(1).await, None);
    }

    /// The tasks run on several threads, so requests can come in another order than
    /// they were sent in.
    #[tokio::test]
    async fn a_connect_that_comes_after_its_disconnect_is_not_made() {
        let two = TwoConnects::new();
        two.end(1).await;
        let answer = two.worker.run(connect_with(&two.cfg, true, 1)).await;
        assert!(
            matches!(answer, Response::Connected(_, Err(_))),
            "{answer:?}"
        );
        assert_eq!(*two.connector.begun.lock().unwrap(), 0);
    }

    #[tokio::test]
    async fn a_disconnect_that_comes_after_a_newer_connect_leaves_that_alone() {
        let mut two = TwoConnects::new();
        two.go.iter_mut().for_each(|go| drop(go.take()));
        two.start(2).await.await.unwrap();
        assert_eq!(two.reaches(1).await, Some("old"));
        two.end(1).await;
        assert!(!closed(&two.old));
        assert!(!executed(&two.old).contains(&"CLOSE".to_string()));
        assert_eq!(two.reaches(2).await, Some("old"));
    }

    fn edit(conn: ConnId) -> Request {
        Request::ApplyEdit {
            conn,
            tab: 1,
            number: 7,
            edit: RowEdit::Insert {
                database: "shop".into(),
                table: "orders".into(),
                values: Vec::new(),
            },
        }
    }

    fn edited(answer: Response) -> Result<u64, EditError> {
        match answer {
            Response::EditDone {
                number: 7, result, ..
            } => result,
            other => panic!("another answer: {other:?}"),
        }
    }

    /// The dialog waits for the answer, so there has to be one. And it may only say
    /// that nothing was changed when that is so.
    #[tokio::test]
    async fn a_change_that_ends_halfway_is_not_said_to_have_failed() {
        let db = Arc::new(FakeDatabase::default());
        let (worker, _, _) = worker(&db);
        let cfg = ConnectionConfig::new(DriverKind::MariaDb);
        let result = edited(worker.run(edit(cfg.id)).await);
        assert_eq!(result, Err(EditError::Failed("Not connected".into())));

        connect(&worker, &cfg).await;
        *db.edit_error.lock().unwrap() = Some(DbError::Other("duplicate id".into()));
        let result = edited(worker.run(edit(cfg.id)).await);
        assert_eq!(result, Err(EditError::Failed("duplicate id".into())));

        *db.edit_error.lock().unwrap() = Some(DbError::Unreachable("broken pipe".into()));
        let result = edited(worker.run(edit(cfg.id)).await);
        assert!(matches!(result, Err(EditError::Unknown(_))), "{result:?}");

        db.edit_panics.store(true, Ordering::SeqCst);
        let result = edited(worker.run(edit(cfg.id)).await);
        let wrong = "Something went wrong in Datadam";
        assert_eq!(result, Err(EditError::Unknown(wrong.into())));
    }

    /// Starts a change that the server does not answer yet, and disconnects.
    async fn edit_while_disconnecting(
        db: &Arc<FakeDatabase>,
    ) -> (tokio::task::JoinHandle<Response>, Instant) {
        let (worker, _, _) = worker(db);
        let cfg = ConnectionConfig::new(DriverKind::MariaDb);
        connect(&worker, &cfg).await;
        db.edit_waits.store(true, Ordering::SeqCst);
        let change = tokio::spawn(worker.run(edit(cfg.id)));
        while db.edits.load(Ordering::SeqCst) == 0 {
            tokio::task::yield_now().await;
        }
        let start = Instant::now();
        worker.run(disconnect(cfg.id)).await;
        (change, start)
    }

    #[tokio::test]
    async fn a_change_without_an_answer_ends_with_its_connection() {
        let db = Arc::new(FakeDatabase::default());
        let (change, start) = edit_while_disconnecting(&db).await;
        let answer = tokio::time::timeout(CLOSE_TIMEOUT * 2, change).await;
        db.edit_waits.store(false, Ordering::SeqCst);
        let result = edited(answer.expect("an answer").unwrap());
        assert!(matches!(result, Err(EditError::Unknown(_))), "{result:?}");
        // Closing lets the server finish what it can.
        let took = start.elapsed();
        assert!(took >= CLOSE_TIMEOUT, "{took:?}");
    }

    #[tokio::test]
    async fn a_change_that_is_done_while_the_connection_closes_is_done() {
        let db = Arc::new(FakeDatabase::default());
        let (change, _) = edit_while_disconnecting(&db).await;
        db.edit_waits.store(false, Ordering::SeqCst);
        assert_eq!(edited(change.await.unwrap()), Ok(1));
    }

    const WRONG: &str = "Something went wrong in Datadam";

    /// A keychain that panics.
    struct NoKeychain;

    impl SecretStore for NoKeychain {
        fn get(&self, _: ConnId) -> Result<Option<String>, SecretError> {
            panic!("on purpose")
        }
        fn set(&self, _: ConnId, _: &str) -> Result<(), SecretError> {
            panic!("on purpose")
        }
        fn delete(&self, _: ConnId) -> Result<(), SecretError> {
            panic!("on purpose")
        }
    }

    /// What asks for something waits for the answer, for good if none comes.
    #[tokio::test]
    async fn a_keychain_that_panics_gives_an_answer() {
        let worker = Worker::new(Ports {
            secrets: Arc::new(NoKeychain),
            ..ports()
        });
        let cfg = ConnectionConfig::new(DriverKind::MariaDb);
        let answer = worker.run(connect_with(&cfg, true, 1)).await;
        assert!(
            matches!(&answer, Response::NeedPassword(_, why) if why.to_string().contains(WRONG)),
            "{answer:?}"
        );
        let answer = worker
            .run(Request::TestConnection {
                cfg,
                from_keychain: true,
            })
            .await;
        assert!(matches!(answer, Response::TestResult(Err(e)) if e.contains(WRONG)));
        let answer = worker.run(Request::SavePassword(1, Some("x".into()))).await;
        assert!(matches!(answer, Response::PasswordSaved(1, Err(e)) if e.contains(WRONG)));
        let answer = worker.run(Request::SavePassword(1, None)).await;
        assert!(matches!(answer, Response::PasswordRemoved(1, Err(e)) if e.contains(WRONG)));
    }

    #[tokio::test]
    async fn a_connect_that_panics_gives_an_answer() {
        let db = Arc::new(FakeDatabase::default());
        let (worker, connector, _) = worker(&db);
        connector.panics.store(true, Ordering::SeqCst);
        let cfg = ConnectionConfig::new(DriverKind::MariaDb);
        let answer = worker.run(connect_with(&cfg, false, next_attempt())).await;
        assert!(matches!(answer, Response::Connected(_, Err(e)) if e == WRONG));
        let answer = worker
            .run(Request::TestConnection {
                cfg,
                from_keychain: false,
            })
            .await;
        assert!(matches!(answer, Response::TestResult(Err(e)) if e == WRONG));
    }

    /// Its session may be halfway through something, so it is closed.
    #[tokio::test]
    async fn a_run_that_panics_gives_an_answer_and_loses_its_session() {
        for (in_run, probe) in [(true, false), (false, true), (true, true)] {
            let (db, worker, cfg) = connected().await;
            worker.run(execute(cfg.id, 1, "BEGIN", false)).await;
            db.panics.store(in_run, Ordering::SeqCst);
            db.probe_panics.store(probe, Ordering::SeqCst);
            let Response::QueryDone {
                result,
                lost_session,
                in_transaction,
                session_database,
                ..
            } = worker.run(execute(cfg.id, 1, "SELECT 1", false)).await
            else {
                panic!("another answer");
            };
            assert_eq!(result.is_err(), in_run, "{probe}");
            if let Err(failure) = result {
                assert_eq!(failure.said.message, WRONG);
                assert!(failure.no_answer, "it can have been done");
            }
            assert!(lost_session, "{in_run} {probe}");
            assert_eq!(in_transaction, Some(false));
            assert_eq!(session_database, Some(SessionDatabase::FromSettings));
            assert_eq!(executed(&db).last().unwrap(), "CLOSE");
            // The next run gets a new one.
            db.panics.store(false, Ordering::SeqCst);
            db.probe_panics.store(false, Ordering::SeqCst);
            let next = worker.run(execute(cfg.id, 1, "SELECT 2", false)).await;
            assert!(matches!(next, Response::QueryDone { result: Ok(_), .. }));
        }
    }

    #[tokio::test]
    async fn the_end_of_a_transaction_that_panics_gives_an_answer() {
        let (db, worker, cfg) = connected().await;
        worker.run(execute(cfg.id, 1, "BEGIN", false)).await;
        db.panics.store(true, Ordering::SeqCst);
        let end = Request::EndTransaction {
            tab: 1,
            commit: true,
        };
        let Response::TransactionEnded {
            result,
            in_transaction,
            lost_session,
            ..
        } = worker.run(end).await
        else {
            panic!("another answer");
        };
        assert_eq!(result, Err(EditError::Unknown(WRONG.into())));
        assert_eq!((in_transaction, lost_session), (Some(false), true));
        db.close_panics.store(true, Ordering::SeqCst);
        db.panics.store(false, Ordering::SeqCst);
        worker.run(execute(cfg.id, 2, "SELECT 1", false)).await;
        let answer = worker.run(Request::CloseSession(2)).await;
        assert!(matches!(answer, Response::SessionClosed(2)));
    }

    /// Only a commit can have been done before the connection broke.
    #[tokio::test]
    async fn a_commit_without_an_answer_is_not_said_to_have_failed() {
        let gone = || DbError::Unreachable("broken pipe".into());
        let deadlock = || DbError::Other("deadlock".into());
        for (commit, error, unknown) in [
            (true, gone(), true),
            (true, deadlock(), false),
            (false, gone(), false),
        ] {
            let (db, worker, cfg) = connected().await;
            worker.run(execute(cfg.id, 1, "BEGIN", false)).await;
            let said = error.to_string();
            *db.session_error.lock().unwrap() = Some(error);
            let end = Request::EndTransaction { tab: 1, commit };
            let Response::TransactionEnded { result, .. } = worker.run(end).await else {
                panic!("another answer");
            };
            let expected = if unknown {
                EditError::Unknown(said)
            } else {
                EditError::Failed(said)
            };
            assert_eq!(result, Err(expected));
        }
    }

    /// Everything else that a window waits for.
    #[tokio::test]
    async fn a_question_that_panics_gives_an_answer() {
        let (db, worker, cfg) = connected().await;
        db.panics.store(true, Ordering::SeqCst);
        let conn = cfg.id;
        let (tab, number, round) = (1, 1, 1);
        let names = || ("shop".to_string(), "orders".to_string());
        let key = RowKey(vec![("id".into(), "1".into())]);

        let select = select_table(conn, "", ConnectionMode::Normal);
        let answer = worker.run(select).await;
        assert!(
            matches!(&answer, Response::QueryDone { result: Err(e), .. } if e.said.message == WRONG),
            "{answer:?}"
        );

        let (database, table) = names();
        let fetch = Request::FetchRow {
            conn,
            number,
            database,
            table,
            key: key.clone(),
        };
        let answer = worker.run(fetch).await;
        assert!(matches!(answer, Response::RowFetched { result: Err(e), .. } if e == WRONG));

        let answer = worker.run(Request::ListDatabases(conn)).await;
        assert!(matches!(answer, Response::Databases(_, Err(e)) if e == WRONG));
        let (database, table) = names();
        let list = Request::ListTables { conn, database };
        let answer = worker.run(list).await;
        assert!(matches!(answer, Response::Tables(_, _, Err(e)) if e == WRONG));
        let database = names().0;
        let structure = Request::LoadStructure {
            conn,
            tab,
            database,
            table,
        };
        let answer = worker.run(structure).await;
        assert!(matches!(answer, Response::Structure(_, Err(e)) if e == WRONG));
        let (database, table) = names();
        let props = Request::TableProps {
            conn,
            tab,
            database,
            table,
        };
        let answer = worker.run(props).await;
        assert!(matches!(answer, Response::TableProps(_, Err(e)) if e == WRONG));
        let (database, table) = names();
        let count = Request::CountRows {
            conn,
            tab,
            database,
            table,
        };
        let answer = worker.run(count).await;
        assert!(matches!(answer, Response::RowCount(_, Err(e)) if e == WRONG));
        let database = names().0;
        let keys = Request::ForeignKeys {
            conn,
            round,
            database,
        };
        let answer = worker.run(keys).await;
        assert!(matches!(answer, Response::ForeignKeys { result: Err(e), .. } if e == WRONG));
        let database = names().0;
        let schema = Request::LoadSchema {
            conn,
            round,
            database,
        };
        let answer = worker.run(schema).await;
        assert!(matches!(answer, Response::SchemaLoaded { result: Err(e), .. } if e == WRONG));
        let (database, table) = names();
        let referenced = Request::FetchReferenced {
            conn,
            peek: 1,
            database,
            table,
            key,
        };
        let answer = worker.run(referenced).await;
        assert!(matches!(answer, Response::Referenced(_, Err(e)) if e == WRONG));
        let (database, table) = names();
        let mut graph = RowGraph::open(database, table, Vec::new(), Vec::new());
        let lookup = Request::RowLookup {
            conn,
            tab,
            round,
            lookup: graph.next_lookups().remove(0),
        };
        let answer = worker.run(lookup).await;
        assert!(
            matches!(
                &answer,
                Response::RowLookup {
                    answer: Answer::Relations(Err(LookupError::Failed(e))),
                    ..
                } if e == WRONG
            ),
            "{answer:?}"
        );
    }
}
