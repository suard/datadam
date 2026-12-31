//! Background worker: all database I/O runs as async tasks on the tokio
//! runtime, so the UI thread never blocks. The UI sends [`Request`]s and gets
//! a [`Response`] back as a message.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use datadam_core::domain::{
    Cell, FirstRows, ForeignKey, PeekRow, ResultSet, RowEdit, RowKey, Schema, ServerInfo,
    TableInfo, TableProps, TableStructure,
};
use datadam_core::domain::{ConnId, ConnectionConfig, ConnectionMode, Dialect, sql};
use datadam_core::domain::{Progress, Release, Version};
use datadam_core::error::{DbError, OnlyOnce, SecretError, UpdateError};
use datadam_core::ports::{
    Connector, Database, ExportFiles, Installer, ReleaseSource, SecretStore, Session,
};
use datadam_core::usecase::export_all::{ExportJob, Exported, export_all};
use datadam_core::usecase::row_graph::{Answer, Lookup, LookupError, Wanted};
use datadam_core::usecase::run::check_table_select;
use datadam_core::usecase::stop::STOPPED;
use datadam_core::usecase::update;

use iced::futures::future::join_all;

use crate::version;

pub type TabId = u64;

#[derive(Debug)]
pub enum Request {
    /// Connects; with `from_keychain` the password is read from the keychain first.
    Connect {
        cfg: ConnectionConfig,
        from_keychain: bool,
    },
    Disconnect(ConnId),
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
    /// Runs one query again and writes all its rows, until its job is stopped.
    ExportAll {
        conn: ConnId,
        tab: TabId,
        job: ExportJob,
        not_on_new: Option<String>,
        /// Else the session is closed after it.
        keep_session: bool,
    },
    /// Runs SQL from a SQL tab on that tab's own session (opened on first
    /// use); with `begin` a transaction is started first.
    Execute {
        conn: ConnId,
        tab: TabId,
        database: Option<String>,
        sql: String,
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
    /// Loads one row, untruncated, for the row editor.
    FetchRow {
        conn: ConnId,
        tab: TabId,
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
    /// Saves a row edit from the row editor.
    ApplyEdit {
        conn: ConnId,
        tab: TabId,
        edit: RowEdit,
    },
    CheckUpdate,
    /// Downloads a release and makes it ready to install.
    PrepareUpdate(Release, Arc<Progress>),
    InstallUpdate,
    /// Starts the version that is now on disk.
    RelaunchUpdate,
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

impl EditError {
    /// The server can have made the change before it was gone.
    fn of_change(e: DbError) -> Self {
        match e {
            DbError::Unreachable(_) => Self::Unknown(err(e)),
            e => Self::Failed(err(e)),
        }
    }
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
    QueryDone {
        tab: TabId,
        sql: String,
        result: Result<Vec<ResultSet>, DbError>,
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
    Exported {
        tab: TabId,
        sql: String,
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
    RowFetched(TabId, Result<Vec<Cell>, String>),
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
        edit: RowEdit,
        result: Result<u64, EditError>,
    },
    UpdateChecked(Result<Release, UpdateError>),
    UpdatePrepared(Result<(), UpdateError>),
    UpdateInstalled(Result<Version, UpdateError>),
    UpdateRelaunched(Result<(), UpdateError>),
    UpdateCleanedUp,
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

async fn load_schema(conn: &dyn Database, database: &str) -> Result<Arc<Schema>, DbError> {
    let tables = conn.list_tables(database).await?;
    let columns = conn.columns(database).await?;
    // Without the keys there are still names to suggest.
    let keys = conn.foreign_keys(database).await.unwrap_or_default();
    Ok(Arc::new(Schema::new(tables, columns, keys)))
}

type ConnMap = Arc<Mutex<HashMap<ConnId, Arc<dyn Database>>>>;

/// The session of a SQL tab.
#[derive(Clone)]
struct TabSession {
    conn: ConnId,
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
    /// The sessions of these tabs, which have none any more.
    fn take(&mut self, which: impl Fn(TabId, ConnId) -> bool) -> Vec<Arc<dyn Session>> {
        let taken = self.open.extract_if(|tab, s| which(*tab, s.conn));
        taken.map(|(_, s)| s.session).collect()
    }
}

type SessionMap = Arc<Mutex<Sessions>>;

/// How long closing a connection may take before we give up on it.
const CLOSE_TIMEOUT: Duration = Duration::from_secs(2);

/// Owns the open connections. [`Worker::run`] turns a [`Request`] into a
/// future that the UI runtime executes off the UI thread.
pub struct Worker {
    conns: ConnMap,
    sessions: SessionMap,
    connector: Arc<dyn Connector>,
    secrets: Arc<dyn SecretStore>,
    releases: Arc<dyn ReleaseSource>,
    installer: Arc<dyn Installer>,
    exports: Arc<dyn ExportFiles>,
    /// Held by the job that uses the update folder: one at a time, in order.
    installing: Arc<tokio::sync::Mutex<()>>,
}

/// What a request runs with.
#[derive(Clone)]
struct Env {
    conns: ConnMap,
    sessions: SessionMap,
    connector: Arc<dyn Connector>,
    secrets: Arc<dyn SecretStore>,
    releases: Arc<dyn ReleaseSource>,
    installer: Arc<dyn Installer>,
    exports: Arc<dyn ExportFiles>,
    /// Held by the job that uses the update folder: one at a time, in order.
    installing: Arc<tokio::sync::Mutex<()>>,
}

impl Worker {
    pub fn new(
        connector: Arc<dyn Connector>,
        secrets: Arc<dyn SecretStore>,
        releases: Arc<dyn ReleaseSource>,
        installer: Arc<dyn Installer>,
        exports: Arc<dyn ExportFiles>,
    ) -> Self {
        Self {
            conns: ConnMap::default(),
            sessions: SessionMap::default(),
            connector,
            secrets,
            releases,
            installer,
            exports,
            installing: Arc::default(),
        }
    }

    pub fn run(&self, req: Request) -> impl Future<Output = Response> + Send + 'static {
        handle(
            req,
            Env {
                conns: self.conns.clone(),
                sessions: self.sessions.clone(),
                connector: self.connector.clone(),
                secrets: self.secrets.clone(),
                releases: self.releases.clone(),
                installer: self.installer.clone(),
                exports: self.exports.clone(),
                installing: self.installing.clone(),
            },
        )
    }
}

/// Runs a blocking keychain call off the async runtime's threads.
async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    tokio::task::spawn_blocking(f)
        .await
        .expect("keychain task panicked")
}

/// Runs a blocking update call that changes the app on disk or starts it:
/// quitting waits for it. It always gives an answer, also when the call
/// panics: the app waits for one.
async fn updating<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, UpdateError> + Send + 'static,
) -> Result<T, UpdateError> {
    tokio::task::spawn_blocking(f)
        .await
        .unwrap_or_else(|_| Err(update_panicked()))
}

/// Like [`updating`], for calls that wait for the network. On a thread of its
/// own, which dies with the process: the runtime would wait for it, and keep
/// a Datadam that was quit alive until the network gives up.
async fn downloading<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, UpdateError> + Send + 'static,
) -> Result<T, UpdateError> {
    let (answer, answered) = tokio::sync::oneshot::channel();
    // A panic, or no thread at all, drops `answer`.
    let _ = std::thread::Builder::new()
        .name("update".into())
        .spawn(move || {
            let _ = answer.send(f());
        });
    answered.await.unwrap_or_else(|_| Err(update_panicked()))
}

/// What the user hears when an update call panicked.
pub(crate) fn update_panicked() -> UpdateError {
    UpdateError::Install("Something went wrong in Datadam".into())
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

fn get(conns: &ConnMap, id: ConnId) -> Result<Arc<dyn Database>, String> {
    conns
        .lock()
        .unwrap()
        .get(&id)
        .cloned()
        .ok_or_else(|| "Not connected".to_string())
}

/// The tab's session on `conn`, opened if it has none (or one on another
/// connection, which is closed first). An idle session is checked first and
/// quietly replaced when the server dropped it; one with an open transaction
/// is used as it is, so losing it is reported. With `not_on_new` it is not
/// replaced: that is then the error. A new one is on the connection that was
/// there at the start: a later one can be to another server.
async fn session(
    conns: &ConnMap,
    sessions: &SessionMap,
    conn: ConnId,
    tab: TabId,
    not_on_new: Option<String>,
) -> Result<Arc<dyn Session>, DbError> {
    let db = get(conns, conn);
    let existing = sessions.lock().unwrap().open.get(&tab).cloned();
    match existing {
        Some(t) if t.conn == conn && t.in_transaction => return Ok(t.session),
        Some(t) if t.conn == conn => match t.session.in_transaction().await {
            Ok(open) => {
                set_in_transaction(sessions, tab, &t.session, open);
                return Ok(t.session);
            }
            Err(DbError::Unreachable(_)) => forget(sessions, tab, &t.session).await,
            Err(e) => return Err(e),
        },
        Some(t) => forget(sessions, tab, &t.session).await,
        None => {}
    }
    if sessions.lock().unwrap().closed.contains(&tab) {
        return Err(DbError::Other("The tab was closed".into()));
    }
    let db = db.map_err(DbError::Unreachable)?;
    if let Some(reason) = not_on_new {
        return Err(DbError::OnlyOnce(OnlyOnce::SessionClosed(reason)));
    }
    let s = db.open_session().await?;
    // The tab may have closed, or the connection gone, while it opened.
    let kept = {
        let mut map = sessions.lock().unwrap();
        let current = conns.lock().unwrap().get(&conn).cloned();
        let still = !map.closed.contains(&tab) && current.is_some_and(|c| Arc::ptr_eq(&c, &db));
        if still {
            map.open.insert(
                tab,
                TabSession {
                    conn,
                    session: s.clone(),
                    in_transaction: false,
                },
            );
        }
        still
    };
    if !kept {
        let _ = tokio::time::timeout(CLOSE_TIMEOUT, s.close()).await;
        return Err(DbError::Other(
            "The tab or its connection was closed".into(),
        ));
    }
    Ok(s)
}

fn session_of(sessions: &SessionMap, tab: TabId) -> Option<Arc<dyn Session>> {
    let map = sessions.lock().unwrap();
    map.open.get(&tab).map(|t| t.session.clone())
}

/// Whether `session` is still the one of the tab: it can be closed, and another
/// one opened, while something runs on it.
fn is_current(sessions: &SessionMap, tab: TabId, session: &Arc<dyn Session>) -> bool {
    session_of(sessions, tab).is_some_and(|open| Arc::ptr_eq(&open, session))
}

fn set_in_transaction(sessions: &SessionMap, tab: TabId, session: &Arc<dyn Session>, open: bool) {
    if let Some(t) = sessions.lock().unwrap().open.get_mut(&tab)
        && Arc::ptr_eq(&t.session, session)
    {
        t.in_transaction = open;
    }
}

/// Drops `session` from the tab (if it is still the tab's) and closes it.
async fn forget(sessions: &SessionMap, tab: TabId, session: &Arc<dyn Session>) {
    {
        let mut map = sessions.lock().unwrap();
        if map
            .open
            .get(&tab)
            .is_some_and(|t| Arc::ptr_eq(&t.session, session))
        {
            map.open.remove(&tab);
        }
    }
    let _ = tokio::time::timeout(CLOSE_TIMEOUT, session.close()).await;
}

/// Asks the server whether a transaction is open on `session` after a run or an
/// ending. A session that is closed has none; a failing check means unknown.
async fn transaction_state(
    sessions: &SessionMap,
    tab: TabId,
    session: &Arc<dyn Session>,
) -> Option<bool> {
    if is_current(sessions, tab, session)
        && let Ok(open) = session.in_transaction().await
    {
        set_in_transaction(sessions, tab, session, open);
        return Some(open);
    }
    (!is_current(sessions, tab, session)).then_some(false)
}

/// Where the tab's session is after a run in `chosen`. The server is only asked
/// when nothing was chosen; else it is there, as far as the SQL can tell.
/// `used` is the session that it ran on, if it came that far.
async fn session_database(
    conns: &ConnMap,
    sessions: &SessionMap,
    (conn, tab): (ConnId, TabId),
    used: Option<&Arc<dyn Session>>,
    chosen: Option<&str>,
    sql: &str,
    ok: bool,
) -> Option<SessionDatabase> {
    let open = sessions.lock().unwrap().open.get(&tab).cloned();
    let its_own = |t: &TabSession| used.is_none_or(|used| Arc::ptr_eq(&t.session, used));
    let Some(open) = open.filter(its_own) else {
        return Some(SessionDatabase::FromSettings);
    };
    let dialect = get(conns, conn).ok()?.server_info().flavor.dialect();
    if dialect != Dialect::MySql {
        return None;
    }
    Some(match chosen.filter(|d| !d.is_empty()) {
        None => match open.session.current_database().await {
            Ok(database) => SessionDatabase::In(database),
            Err(_) => SessionDatabase::Unknown,
        },
        Some(chosen) if ok && !sql::may_change_database(sql) => {
            SessionDatabase::In(Some(chosen.into()))
        }
        // A run that failed may not even have come there.
        Some(_) => SessionDatabase::Unknown,
    })
}

/// Closes and forgets the sessions `which` picks, all at the same time: a
/// server that does not answer costs one time limit, not one for each.
async fn close_sessions(sessions: &SessionMap, which: impl Fn(TabId, ConnId) -> bool) {
    let closing = sessions.lock().unwrap().take(which);
    close_all(closing).await;
}

async fn close_all(closing: Vec<Arc<dyn Session>>) {
    let closing = closing
        .iter()
        .map(|s| tokio::time::timeout(CLOSE_TIMEOUT, s.close()));
    join_all(closing).await;
}

async fn row_lookup(db: Result<Arc<dyn Database>, String>, lookup: &Lookup) -> Answer {
    let failed = |e| match e {
        DbError::TimedOut(_) => LookupError::TimedOut,
        e => LookupError::Failed(err(e)),
    };
    let db = db.map_err(LookupError::Failed);
    let limit_of_time = lookup.time_limit;
    match &lookup.wanted {
        Wanted::Relations { database, table } => Answer::Relations(match db {
            Ok(db) => {
                let found = db.table_relations(database, table, limit_of_time).await;
                found.map_err(failed)
            }
            Err(e) => Err(e),
        }),
        Wanted::Row {
            database,
            table,
            key,
        } => Answer::Row(match db {
            Ok(db) => {
                let limit = Some(limit_of_time);
                let found = db.fetch_referenced(database, table, key, limit).await;
                found.map_err(failed)
            }
            Err(e) => Err(e),
        }),
        Wanted::Referring {
            database,
            table,
            key,
            limit,
        } => Answer::Referring(match db {
            Ok(db) => {
                let found = db
                    .fetch_referring(database, table, key, *limit, limit_of_time)
                    .await;
                found.map_err(failed)
            }
            Err(e) => Err(e),
        }),
    }
}

/// Whether the session was lost in a run, which closes it, and whether a
/// transaction is open on it now. `used` is the session that it ran on, if it
/// came that far.
async fn after_run<T>(
    sessions: &SessionMap,
    tab: TabId,
    used: Option<Arc<dyn Session>>,
    result: &Result<T, DbError>,
) -> (bool, Option<bool>) {
    let ran = used.is_some();
    let Some(session) = used.or_else(|| session_of(sessions, tab)) else {
        return (false, Some(false));
    };
    if ran && matches!(result, Err(DbError::Unreachable(_))) && is_current(sessions, tab, &session)
    {
        forget(sessions, tab, &session).await;
        return (true, Some(false));
    }
    (false, transaction_state(sessions, tab, &session).await)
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
        installing,
    } = env;
    match req {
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
            let turn = installing.lock_owned().await;
            let install = move || {
                let _turn = turn;
                installer.install()
            };
            Response::UpdateInstalled(updating(install).await)
        }
        Request::RelaunchUpdate => {
            let turn = installing.lock_owned().await;
            let relaunch = move || {
                let _turn = turn;
                installer.relaunch()
            };
            Response::UpdateRelaunched(updating(relaunch).await)
        }
        Request::CleanUpUpdate { staged_too } => {
            let turn = installing.lock_owned().await;
            let clean_up = move || {
                let _turn = turn;
                if staged_too || installer.staged().is_none() {
                    installer.clean_up();
                }
                Ok(())
            };
            // Nothing depends on it: what is left goes the next time.
            let _ = updating(clean_up).await;
            Response::UpdateCleanedUp
        }
        Request::Connect { cfg, from_keychain } => {
            let id = cfg.id;
            let cfg = match with_keychain_password(&secrets, cfg, from_keychain).await {
                Ok(cfg) => cfg,
                Err(e) => return Response::NeedPassword(id, e),
            };
            let result = connector.connect(&cfg).await.map_err(err).map(|c| {
                let info = c.server_info().clone();
                // A tab never goes on in a session of the one it replaces. In
                // the order of `session`, which can be opening one.
                let mut open = sessions.lock().unwrap();
                conns.lock().unwrap().insert(cfg.id, c);
                let older = open.take(|_, conn| conn == cfg.id);
                drop(open);
                if !older.is_empty() {
                    tokio::spawn(close_all(older));
                }
                info
            });
            Response::Connected(cfg.id, result)
        }
        Request::Disconnect(id) => {
            // Forget the connection first, so no session opens on it anymore.
            let conn = conns.lock().unwrap().remove(&id);
            let close = async {
                if let Some(conn) = conn {
                    let _ = tokio::time::timeout(CLOSE_TIMEOUT, conn.close()).await;
                }
            };
            tokio::join!(close_sessions(&sessions, |_, c| c == id), close);
            Response::Disconnected(id)
        }
        Request::TestConnection { cfg, from_keychain } => {
            let cfg = match with_keychain_password(&secrets, cfg, from_keychain).await {
                Ok(cfg) => cfg,
                Err(e) => {
                    return Response::TestResult(Err(format!("{e}; type the password to test")));
                }
            };
            let result = match connector.connect(&cfg).await {
                Ok(c) => {
                    let info = c.server_info().clone();
                    let _ = tokio::time::timeout(CLOSE_TIMEOUT, c.close()).await;
                    Ok(info)
                }
                Err(e) => Err(err(e)),
            };
            Response::TestResult(result)
        }
        Request::SavePassword(id, password) => {
            blocking(move || match password {
                Some(p) => {
                    Response::PasswordSaved(id, secrets.set(id, &p).map_err(|e| e.to_string()))
                }
                None => {
                    Response::PasswordRemoved(id, secrets.delete(id).map_err(|e| e.to_string()))
                }
            })
            .await
        }
        Request::ListDatabases(id) => {
            let result = match get(&conns, id) {
                Ok(c) => c.list_databases().await.map_err(err),
                Err(e) => Err(e),
            };
            Response::Databases(id, result)
        }
        Request::ListTables { conn, database } => {
            let result = match get(&conns, conn) {
                Ok(c) => c.list_tables(&database).await.map_err(err),
                Err(e) => Err(e),
            };
            Response::Tables(conn, database, result)
        }
        Request::LoadStructure {
            conn,
            tab,
            database,
            table,
        } => {
            let result = match get(&conns, conn) {
                Ok(c) => c.table_structure(&database, &table).await.map_err(err),
                Err(e) => Err(e),
            };
            Response::Structure(tab, result)
        }
        Request::TableProps {
            conn,
            tab,
            database,
            table,
        } => {
            let result = match get(&conns, conn) {
                Ok(c) => c
                    .table_properties(&database, &table)
                    .await
                    .map(Box::new)
                    .map_err(err),
                Err(e) => Err(e),
            };
            Response::TableProps(tab, result)
        }
        Request::CountRows {
            conn,
            tab,
            database,
            table,
        } => {
            let result = match get(&conns, conn) {
                Ok(c) => c.count_rows(&database, &table).await.map_err(err),
                Err(e) => Err(e),
            };
            Response::RowCount(tab, result)
        }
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
        } => {
            let mut used = None;
            let result = async {
                let s = session(&conns, &sessions, conn, tab, not_on_new.clone()).await?;
                used = Some(s.clone());
                if again {
                    return s.run_again(&sql, database.as_deref(), max_rows).await;
                }
                if begin {
                    s.begin().await?;
                }
                s.run(&sql, database.as_deref(), max_rows, &first).await
            }
            .await;
            let (lost_session, in_transaction) =
                after_run(&sessions, tab, used.clone(), &result).await;
            let result = result.map_err(|e| say_closed(e, not_on_new.filter(|_| again)));
            let session_database = session_database(
                &conns,
                &sessions,
                (conn, tab),
                used.as_ref(),
                database.as_deref(),
                &sql,
                result.is_ok(),
            )
            .await;
            Response::QueryDone {
                tab,
                sql,
                result,
                lost_session,
                in_transaction,
                session_database,
            }
        }
        Request::ExportAll {
            conn,
            tab,
            job,
            not_on_new,
            keep_session,
        } => {
            let before = session_of(&sessions, tab);
            let mut used = None;
            let export = async {
                let s = session(&conns, &sessions, conn, tab, not_on_new.clone()).await?;
                used = Some(s.clone());
                export_all(&*s, &*exports, &job).await
            };
            let result = match job.stop.unless_stopped(export).await {
                Some(result) if !job.stop.is_stopped() => result,
                // Its session is no use any more: closing it ends the query, or
                // the question whether it still works.
                _ => {
                    if let Some(used) = used.as_ref().or(before.as_ref()) {
                        forget(&sessions, tab, used).await;
                    }
                    return Response::Exported {
                        tab,
                        sql: job.sql,
                        result: Err(DbError::Other(STOPPED.into())),
                        lost_session: false,
                        in_transaction: Some(false),
                    };
                }
            };
            let (lost_session, in_transaction) =
                after_run(&sessions, tab, used.clone(), &result).await;
            if let Some(used) = used.filter(|_| !keep_session && !lost_session) {
                forget(&sessions, tab, &used).await;
            }
            let result = result.map_err(|e| say_closed(e, not_on_new));
            Response::Exported {
                tab,
                sql: job.sql,
                result,
                lost_session,
                in_transaction,
            }
        }
        Request::EndTransaction { tab, commit } => {
            let s = session_of(&sessions, tab);
            let result = match &s {
                Some(s) if commit => s.commit().await,
                Some(s) => s.rollback().await,
                None => Err(DbError::Other(
                    "No open transaction: the tab has no session".into(),
                )),
            };
            let (lost_session, in_transaction) = after_run(&sessions, tab, s, &result).await;
            // What the server did not commit it rolls back.
            let result = result.map_err(|e| match commit {
                true => EditError::of_change(e),
                false => EditError::Failed(err(e)),
            });
            Response::TransactionEnded {
                tab,
                commit,
                result,
                in_transaction,
                lost_session,
            }
        }
        Request::CloseSession(tab) => {
            sessions.lock().unwrap().closed.insert(tab);
            close_sessions(&sessions, |t, _| t == tab).await;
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
            let (sql, result) = match get(&conns, conn) {
                Ok(c) => {
                    let sql = c.select_table_sql(&database, &table, &filter, &order_by, limit);
                    let result =
                        match check_table_select(c.server_info().flavor.dialect(), &sql, mode) {
                            Ok(()) => c.execute(&sql, None, limit).await,
                            Err(e) => Err(DbError::Other(e)),
                        };
                    (sql, result)
                }
                Err(e) => (String::new(), Err(DbError::Other(e))),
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
            tab,
            database,
            table,
            key,
        } => {
            let result = match get(&conns, conn) {
                Ok(c) => c.fetch_row(&database, &table, &key).await.map_err(err),
                Err(e) => Err(e),
            };
            Response::RowFetched(tab, result)
        }
        Request::ForeignKeys {
            conn,
            round,
            database,
        } => {
            let result = match get(&conns, conn) {
                Ok(c) => c.foreign_keys(&database).await.map_err(err),
                Err(e) => Err(e),
            };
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
            let result = match get(&conns, conn) {
                Ok(c) => load_schema(&*c, &database).await.map_err(err),
                Err(e) => Err(e),
            };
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
            let result = match get(&conns, conn) {
                Ok(c) => c
                    .fetch_referenced(&database, &table, &key, None)
                    .await
                    .map_err(err),
                Err(e) => Err(e),
            };
            Response::Referenced(peek, result)
        }
        Request::RowLookup {
            conn,
            tab,
            round,
            lookup,
        } => {
            let answer = row_lookup(get(&conns, conn), &lookup).await;
            Response::RowLookup {
                conn,
                tab,
                round,
                lookup,
                answer,
            }
        }
        Request::ApplyEdit { conn, tab, edit } => {
            let result = match get(&conns, conn) {
                Ok(c) => c.apply_edit(&edit).await.map_err(EditError::of_change),
                Err(e) => Err(EditError::Failed(e)),
            };
            Response::EditDone {
                conn,
                tab,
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
    use datadam_core::domain::{Blocked, DriverKind, TableColumn, TableKind};
    use datadam_core::ports::IN_TRANSACTION;
    use datadam_core::testing::{
        FakeConnector, FakeDatabase, FakeInstaller, FakeReleases, MemoryExports, MemorySecrets,
    };
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, Ordering};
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

    const SLOW: Duration = Duration::from_secs(1);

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
        let worker = Worker::new(
            Arc::new(FakeConnector::refusing()),
            Arc::new(MemorySecrets::default()),
            slow.clone(),
            slow.clone(),
            Arc::new(MemoryExports::default()),
        );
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
        let worker = Worker::new(
            Arc::new(FakeConnector::refusing()),
            Arc::new(MemorySecrets::default()),
            Arc::new(FakeReleases::default()),
            installer.clone(),
            Arc::new(MemoryExports::default()),
        );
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

    fn worker(db: &Arc<FakeDatabase>) -> (Worker, Arc<FakeConnector>, Arc<MemorySecrets>) {
        let connector = Arc::new(FakeConnector::to(db.clone()));
        let secrets = Arc::new(MemorySecrets::default());
        let worker = Worker::new(
            connector.clone(),
            secrets.clone(),
            Arc::new(FakeReleases::default()),
            Arc::new(FakeInstaller::default()),
            Arc::new(MemoryExports::default()),
        );
        (worker, connector, secrets)
    }

    async fn connect(worker: &Worker, cfg: &ConnectionConfig) {
        let resp = worker
            .run(Request::Connect {
                cfg: cfg.clone(),
                from_keychain: false,
            })
            .await;
        assert!(matches!(resp, Response::Connected(_, Ok(_))), "{resp:?}");
    }

    #[tokio::test]
    async fn connect_takes_the_password_from_the_keychain() {
        let db = Arc::new(FakeDatabase::default());
        let (worker, connector, secrets) = worker(&db);
        let cfg = ConnectionConfig::new(DriverKind::MariaDb);
        secrets.set(cfg.id, "from keychain").unwrap();
        let from_keychain = true;
        worker.run(Request::Connect { cfg, from_keychain }).await;
        assert_eq!(
            connector.connects.lock().unwrap()[0].password,
            "from keychain"
        );
    }

    #[tokio::test]
    async fn disconnecting_from_a_dead_server_takes_one_time_limit() {
        let db = Arc::new(FakeDatabase::default());
        let (worker, _, _) = worker(&db);
        let cfg = ConnectionConfig::new(DriverKind::MariaDb);
        connect(&worker, &cfg).await;
        for tab in 1..=3 {
            let run = Request::Execute {
                conn: cfg.id,
                tab,
                database: None,
                sql: "SELECT 1".into(),
                max_rows: 10,
                begin: false,
                again: false,
                not_on_new: None,
                first: Arc::default(),
            };
            worker.run(run).await;
        }
        assert_eq!(*db.sessions.lock().unwrap(), 3);
        db.close_hangs.store(true, Ordering::SeqCst);
        let start = Instant::now();
        worker.run(Request::Disconnect(cfg.id)).await;
        let took = start.elapsed();
        assert!(took < CLOSE_TIMEOUT * 3 / 2, "{took:?}");
    }

    /// A worker on two servers. The session on the first one stops at `at`,
    /// and stays there until it `fails`.
    async fn on_two_servers(
        at: &str,
    ) -> (
        Worker,
        ConnectionConfig,
        Arc<FakeDatabase>,
        Arc<FakeDatabase>,
    ) {
        let (first, second) = (
            Arc::new(FakeDatabase::default()),
            Arc::new(FakeDatabase::default()),
        );
        *first.stops_at.lock().unwrap() = Some(at.into());
        let hosts = [
            ("first".into(), first.clone()),
            ("second".into(), second.clone()),
        ];
        let worker = Worker::new(
            Arc::new(FakeConnector::to_hosts(hosts.into())),
            Arc::new(MemorySecrets::default()),
            Arc::new(FakeReleases::default()),
            Arc::new(FakeInstaller::default()),
            Arc::new(MemoryExports::default()),
        );
        let mut cfg = ConnectionConfig::new(DriverKind::MariaDb);
        cfg.host = "first".into();
        connect(&worker, &cfg).await;
        (worker, cfg, first, second)
    }

    async fn move_to_second(worker: &Worker, cfg: &mut ConnectionConfig) {
        worker.run(Request::Disconnect(cfg.id)).await;
        cfg.host = "second".into();
        connect(worker, cfg).await;
    }

    /// The transaction there is not the one of the older run.
    #[tokio::test]
    async fn a_run_that_ends_late_leaves_the_newer_session_alone() {
        let all_rows = |conn, stop: &Arc<datadam_core::usecase::stop::Stop>| Request::ExportAll {
            conn,
            tab: 1,
            job: ExportJob {
                stop: stop.clone(),
                ..json("t.json")
            },
            not_on_new: None,
            keep_session: false,
        };
        for how in ["run", "export", "stopped", "commit"] {
            let at = match how {
                "run" => "SELECT 1",
                "commit" => "COMMIT",
                _ => "again: SELECT 1",
            };
            let (worker, mut cfg, first, second) = on_two_servers(at).await;
            let stop = Arc::default();
            if how == "commit" {
                worker.run(execute(cfg.id, 1, "UPDATE a", true)).await;
            }
            let older = match how {
                "run" => execute(cfg.id, 1, "SELECT 1", false),
                "commit" => Request::EndTransaction {
                    tab: 1,
                    commit: true,
                },
                _ => all_rows(cfg.id, &stop),
            };
            let older = tokio::spawn(worker.run(older));
            while first.stops_at.lock().unwrap().is_some() {
                tokio::task::yield_now().await;
            }
            move_to_second(&worker, &mut cfg).await;
            worker.run(execute(cfg.id, 1, "UPDATE b", true)).await;

            if how == "stopped" {
                stop.stop();
            } else {
                first.fails.store(true, Ordering::SeqCst);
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
            let did = second.executed.lock().unwrap().clone();
            assert_eq!(did, ["START TRANSACTION", "UPDATE b"], "{how}");
        }
    }

    /// The question about it is still on its way.
    #[tokio::test]
    async fn a_session_that_is_checked_when_its_export_stops_is_closed() {
        let (worker, cfg, first, _) = on_two_servers("in_transaction").await;
        first.stops_at.lock().unwrap().take();
        worker.run(execute(cfg.id, 1, "SELECT 1", false)).await;
        assert!(worker.sessions.lock().unwrap().open.contains_key(&1));
        *first.stops_at.lock().unwrap() = Some("in_transaction".into());
        let job = json("t.json");
        let stop = job.stop.clone();
        let export = tokio::spawn(worker.run(Request::ExportAll {
            conn: cfg.id,
            tab: 1,
            job,
            not_on_new: None,
            keep_session: true,
        }));
        while first.stops_at.lock().unwrap().is_some() {
            tokio::task::yield_now().await;
        }
        stop.stop();
        export.await.unwrap();
        assert!(!worker.sessions.lock().unwrap().open.contains_key(&1));
    }

    /// It waits for its session on the first server when the user goes on to
    /// the second one.
    #[tokio::test]
    async fn a_run_never_goes_on_to_another_server() {
        let (worker, mut cfg, first, second) = on_two_servers("in_transaction").await;
        // The question whether the session still works comes after a run too.
        first.stops_at.lock().unwrap().take();
        worker.run(execute(cfg.id, 1, "SELECT 1", false)).await;
        *first.stops_at.lock().unwrap() = Some("in_transaction".into());
        let older = tokio::spawn(worker.run(execute(cfg.id, 1, "DELETE FROM a", false)));
        while first.stops_at.lock().unwrap().is_some() {
            tokio::task::yield_now().await;
        }
        move_to_second(&worker, &mut cfg).await;
        first.fails.store(true, Ordering::SeqCst);
        let Response::QueryDone { result, .. } = older.await.unwrap() else {
            panic!("another answer");
        };
        assert!(result.is_err());
        assert_eq!(second.executed.lock().unwrap().len(), 0);
        let did = first.executed.lock().unwrap().join(", ");
        assert!(!did.contains("DELETE"), "{did}");
    }

    /// Whatever the app thinks: no Disconnect came before the second Connect.
    #[tokio::test]
    async fn a_connect_closes_the_sessions_of_the_connection_it_replaces() {
        let (worker, mut cfg, first, second) = on_two_servers("nothing").await;
        worker.run(execute(cfg.id, 1, "UPDATE a", true)).await;
        let mut other = ConnectionConfig::new(DriverKind::MariaDb);
        other.id = cfg.id + 1;
        other.host = "first".into();
        connect(&worker, &other).await;
        worker.run(execute(other.id, 2, "UPDATE c", true)).await;
        first.close_hangs.store(true, Ordering::SeqCst);
        cfg.host = "second".into();
        let start = std::time::Instant::now();
        connect(&worker, &cfg).await;
        assert!(
            start.elapsed() < CLOSE_TIMEOUT,
            "it waits for the older one"
        );
        let open: Vec<TabId> = worker
            .sessions
            .lock()
            .unwrap()
            .open
            .keys()
            .copied()
            .collect();
        assert_eq!(open, [2], "only those of the same connection");
        worker.run(execute(cfg.id, 1, "UPDATE b", false)).await;
        assert_eq!(second.executed.lock().unwrap()[..], ["UPDATE b"]);
        let did = first.executed.lock().unwrap().clone();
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
        let db = Arc::new(FakeDatabase::default());
        let (worker, _, _) = worker(&db);
        let cfg = ConnectionConfig::new(DriverKind::MariaDb);
        connect(&worker, &cfg).await;
        let select = |filter: &str| Request::SelectTable {
            conn: cfg.id,
            tab: 1,
            database: "shop".into(),
            table: "orders".into(),
            filter: filter.into(),
            order_by: String::new(),
            limit: 10,
            mode: ConnectionMode::Normal,
        };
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
        let select = |filter: &str| Request::SelectTable {
            conn: cfg.id,
            tab: 1,
            database: "shop".into(),
            table: "orders".into(),
            filter: filter.into(),
            order_by: String::new(),
            limit: 10,
            mode: ConnectionMode::ReadOnly,
        };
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
        let connect = || Request::Connect {
            cfg: cfg.clone(),
            from_keychain: true,
        };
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
            sql: sql.into(),
            max_rows: 10,
            begin,
            again: false,
            not_on_new: None,
            first: Arc::default(),
        }
    }

    fn executed(db: &FakeDatabase) -> Vec<String> {
        db.executed.lock().unwrap().clone()
    }

    #[tokio::test]
    async fn a_tab_keeps_its_session_between_runs() {
        let db = Arc::new(FakeDatabase::default());
        let (worker, _, _) = worker(&db);
        let cfg = ConnectionConfig::new(DriverKind::MariaDb);
        connect(&worker, &cfg).await;
        worker.run(execute(cfg.id, 1, "SELECT 1", false)).await;
        worker.run(execute(cfg.id, 1, "SELECT 2", false)).await;
        assert_eq!(*db.sessions.lock().unwrap(), 1);
        worker.run(execute(cfg.id, 2, "SELECT 3", false)).await;
        assert_eq!(*db.sessions.lock().unwrap(), 2);
        assert_eq!(executed(&db), ["SELECT 1", "SELECT 2", "SELECT 3"]);
    }

    #[tokio::test]
    async fn begin_starts_a_transaction_before_the_sql() {
        let db = Arc::new(FakeDatabase::default());
        let (worker, _, _) = worker(&db);
        let cfg = ConnectionConfig::new(DriverKind::MariaDb);
        connect(&worker, &cfg).await;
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
        let db = Arc::new(FakeDatabase::default());
        let (worker, _, _) = worker(&db);
        let cfg = ConnectionConfig::new(DriverKind::MariaDb);
        connect(&worker, &cfg).await;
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
            let db = Arc::new(FakeDatabase::default());
            let (worker, _, _) = worker(&db);
            let cfg = ConnectionConfig::new(DriverKind::MariaDb);
            connect(&worker, &cfg).await;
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

    #[tokio::test]
    async fn a_change_that_ends_halfway_is_not_said_to_have_failed() {
        let db = Arc::new(FakeDatabase::default());
        let (worker, _, _) = worker(&db);
        let cfg = ConnectionConfig::new(DriverKind::MariaDb);
        let edit = async || {
            let edit = Request::ApplyEdit {
                conn: cfg.id,
                tab: 1,
                edit: RowEdit::Insert {
                    database: "shop".into(),
                    table: "orders".into(),
                    values: Vec::new(),
                },
            };
            match worker.run(edit).await {
                Response::EditDone { result, .. } => result,
                other => panic!("another answer: {other:?}"),
            }
        };
        assert_eq!(edit().await, Err(EditError::Failed("Not connected".into())));
        connect(&worker, &cfg).await;
        *db.edit_error.lock().unwrap() = Some(DbError::Other("duplicate id".into()));
        assert_eq!(edit().await, Err(EditError::Failed("duplicate id".into())));
        *db.edit_error.lock().unwrap() = Some(DbError::Unreachable("broken pipe".into()));
        assert_eq!(edit().await, Err(EditError::Unknown("broken pipe".into())));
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
        let db = Arc::new(FakeDatabase::default());
        let (worker, _, _) = worker(&db);
        let cfg = ConnectionConfig::new(DriverKind::MariaDb);
        connect(&worker, &cfg).await;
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
        let db = Arc::new(FakeDatabase::default());
        let (worker, _, _) = worker(&db);
        let cfg = ConnectionConfig::new(DriverKind::MariaDb);
        connect(&worker, &cfg).await;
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
        let db = Arc::new(FakeDatabase::default());
        let (worker, _, _) = worker(&db);
        let cfg = ConnectionConfig::new(DriverKind::MariaDb);
        connect(&worker, &cfg).await;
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
        let db = Arc::new(FakeDatabase::default());
        let (worker, _, _) = worker(&db);
        let cfg = ConnectionConfig::new(DriverKind::MariaDb);
        connect(&worker, &cfg).await;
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
        let db = Arc::new(FakeDatabase::default());
        let (worker, _, _) = worker(&db);
        let cfg = ConnectionConfig::new(DriverKind::MariaDb);
        connect(&worker, &cfg).await;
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
            not_on_new: not_on_new.map(Into::into),
            keep_session: true,
        };
        [more, all]
    }

    /// The error of a run, and whether the session was lost.
    fn outcome(response: Response) -> (Option<DbError>, bool) {
        match response {
            Response::QueryDone {
                result,
                lost_session,
                ..
            } => (result.err(), lost_session),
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
        let db = Arc::new(FakeDatabase::default());
        let (worker, _, _) = worker(&db);
        let cfg = ConnectionConfig::new(DriverKind::MariaDb);
        connect(&worker, &cfg).await;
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
        let db = Arc::new(FakeDatabase::default());
        let (worker, _, _) = worker(&db);
        let cfg = ConnectionConfig::new(DriverKind::MariaDb);
        connect(&worker, &cfg).await;
        worker.run(execute(cfg.id, 1, "SELECT 1", false)).await;
        worker.run(Request::Disconnect(cfg.id)).await;
        assert_eq!(executed(&db).last().unwrap(), "CLOSE");
    }

    #[tokio::test]
    async fn a_lost_session_is_reported_and_replaced() {
        let db = Arc::new(FakeDatabase::default());
        let (worker, _, _) = worker(&db);
        let cfg = ConnectionConfig::new(DriverKind::MariaDb);
        connect(&worker, &cfg).await;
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

    fn json(path: &str) -> ExportJob {
        ExportJob {
            sql: "SELECT 1".into(),
            database: None,
            format: Format::Json,
            options: Options {
                header: true,
                null: "",
                table: String::new(),
                dialect: Dialect::MySql,
            },
            path: Some(path.into()),
            written: Arc::default(),
            stop: Arc::default(),
        }
    }

    #[tokio::test]
    async fn an_export_goes_where_the_ports_say() {
        let db = Arc::new(FakeDatabase::default());
        let exports = Arc::new(MemoryExports::default());
        let worker = Worker::new(
            Arc::new(FakeConnector::to(db)),
            Arc::new(MemorySecrets::default()),
            Arc::new(FakeReleases::default()),
            Arc::new(FakeInstaller::default()),
            exports.clone(),
        );
        let cfg = ConnectionConfig::new(DriverKind::MariaDb);
        connect(&worker, &cfg).await;
        let path = std::path::PathBuf::from("t.json");
        let job = json("t.json");
        let request = Request::ExportAll {
            conn: cfg.id,
            tab: 1,
            job,
            not_on_new: None,
            keep_session: false,
        };
        let Response::Exported { result, .. } = worker.run(request).await else {
            panic!("another answer");
        };
        assert_eq!(result.unwrap().path.as_ref(), Some(&path));
        assert!(worker.sessions.lock().unwrap().open.is_empty());
        assert_eq!(exports.saved.lock().unwrap()[&path], "[]\n");
    }

    /// With the tab still there, as after a Disconnect, and for a table too.
    #[tokio::test]
    async fn a_stopped_export_ends_at_once_and_closes_its_session() {
        for keep_session in [true, false] {
            let db = Arc::new(FakeDatabase::default());
            db.reading_hangs.store(true, Ordering::SeqCst);
            let exports = Arc::new(MemoryExports::default());
            let worker = Worker::new(
                Arc::new(FakeConnector::to(db.clone())),
                Arc::new(MemorySecrets::default()),
                Arc::new(FakeReleases::default()),
                Arc::new(FakeInstaller::default()),
                exports.clone(),
            );
            let cfg = ConnectionConfig::new(DriverKind::MariaDb);
            connect(&worker, &cfg).await;
            let job = json("t.json");
            let stop = job.stop.clone();
            let export = tokio::spawn(worker.run(Request::ExportAll {
                conn: cfg.id,
                tab: 1,
                job,
                not_on_new: None,
                keep_session,
            }));
            while !executed(&db).iter().any(|sql| sql.starts_with("again")) {
                tokio::task::yield_now().await;
            }
            assert!(stop.stop());
            let answer = tokio::time::timeout(Duration::from_secs(1), export).await;
            let (error, lost) = outcome(answer.expect("at once").unwrap());
            assert_eq!(error, Some(DbError::Other(STOPPED.into())));
            assert!(!lost, "nobody has to hear that a session was lost");
            assert_eq!(executed(&db).last().unwrap(), "CLOSE");
            assert!(worker.sessions.lock().unwrap().open.is_empty());
            assert!(exports.saved.lock().unwrap().is_empty());
        }
    }

    /// The tab was closed while it was on its way here.
    #[tokio::test]
    async fn an_export_that_was_stopped_already_does_not_begin() {
        let db = Arc::new(FakeDatabase::default());
        let (worker, _, _) = worker(&db);
        let cfg = ConnectionConfig::new(DriverKind::MariaDb);
        connect(&worker, &cfg).await;
        let mut job = json("t.json");
        job.path = None;
        job.stop.stop();
        let request = Request::ExportAll {
            conn: cfg.id,
            tab: 1,
            job,
            not_on_new: None,
            keep_session: true,
        };
        let (error, _) = outcome(worker.run(request).await);
        assert_eq!(error, Some(DbError::Other(STOPPED.into())));
        assert!(worker.sessions.lock().unwrap().open.is_empty());
        assert!(executed(&db).is_empty(), "it did not even begin");
    }
}
