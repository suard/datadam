//! In-memory fakes of the ports, for tests. Nothing here talks to a server,
//! the keychain or the file system.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Poll, Waker};
use std::time::{Duration, Instant};

use async_trait::async_trait;

use crate::domain::export::Options;
use crate::domain::failure::Failure;
use crate::domain::sql::{self, TxEffect};
use crate::domain::{
    AppConfig, Blocked, Cell, ColumnMeta, ConnId, ConnectionConfig, Dialect, DriverKind, FirstRows,
    ForeignKey, FoundSettings, OffUi, PeekRow, Progress, QueryChange, QueryChanged, ReferringRows,
    Release, ResultSet, RowEdit, RowKey, SavedQuery, Schema, Script, ServerError, ServerInfo,
    Settings, TableColumn, TableInfo, TableProps, TableRelations, TableStructure, Version, off_ui,
};
use crate::error::{
    ConfigError, DbError, ExportError, OpenError, QueryError, SecretError, UpdateError,
};
use crate::ports::{
    ConfigStore, Connector, Database, ExportFile, ExportFiles, IN_TRANSACTION, Installer,
    LicenseFile, Ports, QueryStore, ReleaseSource, RowSink, SecretStore, Session, SettingsStore,
};
use crate::usecase::saved_queries::apply;

thread_local! {
    static READINGS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static CELLS_READ: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// How often this thread read SQL for the suggestions. A long script takes
/// milliseconds, so a key may do it only once.
pub fn readings() -> usize {
    READINGS.get()
}

pub(crate) fn count_reading() {
    READINGS.set(READINGS.get() + 1);
}

/// How many cells of results this thread read: all of a row for `Rows::row`, one
/// for `Rows::cell`, and those of the first rows when `Rows::widest` works out
/// how wide they are. The UI may not read more of them for a bigger result.
pub fn cells_read() -> usize {
    CELLS_READ.get()
}

pub(crate) fn count_cells(cells: usize) {
    CELLS_READ.set(CELLS_READ.get() + cells);
}

/// Runs `job` with an [`OffUi`], for a test that looks at all rows.
pub fn with_off_ui<T>(job: impl FnOnce(&OffUi) -> T) -> T {
    off_ui(job)
}

/// Why `sql` gave nothing, as the worker explains it.
pub fn failure(sql: &Arc<Script>, said: impl Into<ServerError>) -> Box<Failure> {
    let said = said.into();
    Box::new(with_off_ui(|off| Failure::new(sql.clone(), said, off)))
}

/// The same for an error of a port.
pub fn failure_of(sql: &Arc<Script>, error: DbError) -> Box<Failure> {
    Box::new(with_off_ui(|off| Failure::of(sql.clone(), error, off)))
}

/// The query for the rows of a table, as the worker reads it.
pub fn table_script(dialect: Dialect, select: &str, limit: usize) -> Arc<Script> {
    Arc::new(with_off_ui(|off| {
        Script::of_table(dialect, select, limit, off)
    }))
}

/// SQL as the worker reads it.
pub fn script(dialect: Dialect, sql: &str) -> Arc<Script> {
    Arc::new(with_off_ui(|off| Script::analyse(dialect, sql, off)))
}

/// A column that comes from no table.
pub fn column_meta(name: &str, type_name: &str) -> ColumnMeta {
    ColumnMeta {
        name: name.into(),
        type_name: type_name.into(),
        origin: None,
    }
}

/// CSV with a header.
pub fn csv() -> Options {
    Options {
        header: true,
        null: "",
        table: String::new(),
        dialect: Dialect::MySql,
    }
}

/// Fakes for every port: no saved connections, no saved passwords, no server
/// to connect to, and a copy of the app that cannot update itself.
pub fn ports() -> Ports {
    Ports {
        connector: Arc::new(FakeConnector::refusing()),
        secrets: Arc::new(MemorySecrets::default()),
        config: Arc::new(MemoryConfig::default()),
        releases: Arc::new(FakeReleases::default()),
        installer: Arc::new(FakeInstaller::blocked(Blocked::NotBundled)),
        settings: Arc::new(MemorySettings::default()),
        exports: Arc::new(MemoryExports::default()),
        licenses: Arc::new(FakeLicenses::default()),
        queries: Arc::new(MemoryQueries::default()),
    }
}

/// Saved connections in memory.
#[derive(Default)]
pub struct MemoryConfig {
    pub saved: Mutex<AppConfig>,
}

impl ConfigStore for MemoryConfig {
    fn load(&self) -> AppConfig {
        self.saved.lock().unwrap().clone()
    }

    fn save(&self, cfg: &AppConfig) -> Result<(), ConfigError> {
        *self.saved.lock().unwrap() = cfg.clone();
        Ok(())
    }

    fn location(&self) -> Option<String> {
        None
    }
}

/// Saved queries in memory.
#[derive(Default)]
pub struct MemoryQueries {
    /// What is saved. A test changes it as another window would.
    pub saved: Mutex<Vec<SavedQuery>>,
    /// While set, neither reading nor a change works.
    pub error: Mutex<Option<String>>,
    /// When set, the next change says that the file could not be read and is
    /// kept here.
    pub set_aside: Mutex<Option<String>>,
    /// The changes that were asked for, those that failed too.
    pub changes: Mutex<Vec<QueryChange>>,
}

impl QueryStore for MemoryQueries {
    fn list(&self) -> Result<Vec<SavedQuery>, String> {
        match &*self.error.lock().unwrap() {
            Some(error) => Err(error.clone()),
            None => Ok(self.saved.lock().unwrap().clone()),
        }
    }

    fn change(&self, change: QueryChange) -> Result<QueryChanged, QueryError> {
        self.changes.lock().unwrap().push(change.clone());
        if let Some(error) = &*self.error.lock().unwrap() {
            return Err(QueryError::Failed(error.clone()));
        }
        let query = apply(&mut self.saved.lock().unwrap(), change).map_err(QueryError::Refused)?;
        Ok(QueryChanged {
            query,
            set_aside: self.set_aside.lock().unwrap().take(),
        })
    }
}

/// A file with licenses, or none.
#[derive(Default)]
pub struct FakeLicenses {
    pub there: bool,
    /// When set, opening it fails.
    pub error: Mutex<Option<OpenError>>,
    /// How often it was opened.
    pub opened: AtomicUsize,
}

impl LicenseFile for FakeLicenses {
    fn is_there(&self) -> bool {
        self.there
    }

    fn open(&self) -> Result<(), OpenError> {
        self.opened.fetch_add(1, Ordering::SeqCst);
        self.error.lock().unwrap().clone().map_or(Ok(()), Err)
    }
}

/// Finished exports in memory.
#[derive(Default)]
pub struct MemoryExports {
    pub saved: Arc<Mutex<HashMap<PathBuf, String>>>,
    /// While set, an export can't be finished.
    pub error: Arc<Mutex<Option<ExportError>>>,
}

impl ExportFiles for MemoryExports {
    fn create(&self, path: &Path) -> Result<Box<dyn ExportFile>, ExportError> {
        Ok(Box::new(MemoryExport {
            saved: self.saved.clone(),
            error: self.error.clone(),
            path: path.to_path_buf(),
            text: String::new(),
        }))
    }
}

struct MemoryExport {
    saved: Arc<Mutex<HashMap<PathBuf, String>>>,
    error: Arc<Mutex<Option<ExportError>>>,
    path: PathBuf,
    text: String,
}

impl ExportFile for MemoryExport {
    fn write(&mut self, text: &str) -> Result<(), ExportError> {
        self.text += text;
        Ok(())
    }

    fn finish(self: Box<Self>) -> Result<u64, ExportError> {
        if let Some(e) = self.error.lock().unwrap().clone() {
            return Err(e);
        }
        let size = self.text.len() as u64;
        self.saved.lock().unwrap().insert(self.path, self.text);
        Ok(size)
    }
}

/// Saved passwords in memory.
#[derive(Default)]
pub struct MemorySecrets {
    pub passwords: Mutex<HashMap<ConnId, String>>,
    /// Connections whose password can't be opened, until another is saved.
    pub lost: Mutex<HashSet<ConnId>>,
    /// While set, reading a password fails with it.
    pub get_error: Mutex<Option<SecretError>>,
    /// While set, saving a password fails with it.
    pub set_error: Mutex<Option<SecretError>>,
    /// While set, removing a password fails with it.
    pub delete_error: Mutex<Option<SecretError>>,
}

fn fail_with(error: &Mutex<Option<SecretError>>) -> Result<(), SecretError> {
    error.lock().unwrap().clone().map_or(Ok(()), Err)
}

impl SecretStore for MemorySecrets {
    fn get(&self, id: ConnId) -> Result<Option<String>, SecretError> {
        fail_with(&self.get_error)?;
        if self.lost.lock().unwrap().contains(&id) {
            return Err(SecretError::Lost);
        }
        Ok(self.passwords.lock().unwrap().get(&id).cloned())
    }

    fn set(&self, id: ConnId, password: &str) -> Result<(), SecretError> {
        fail_with(&self.set_error)?;
        self.passwords.lock().unwrap().insert(id, password.into());
        self.lost.lock().unwrap().remove(&id);
        Ok(())
    }

    fn delete(&self, id: ConnId) -> Result<(), SecretError> {
        fail_with(&self.delete_error)?;
        self.passwords.lock().unwrap().remove(&id);
        self.lost.lock().unwrap().remove(&id);
        Ok(())
    }
}

/// Hands out a [`FakeDatabase`], or refuses every connection.
pub struct FakeConnector {
    database: Mutex<Option<Arc<FakeDatabase>>>,
    /// Other databases by their host, for a test that needs more than one.
    hosts: HashMap<String, Arc<FakeDatabase>>,
    /// The config of each connect, password included.
    pub connects: Mutex<Vec<ConnectionConfig>>,
    /// While set, connecting panics.
    pub panics: AtomicBool,
}

impl FakeConnector {
    pub fn refusing() -> Self {
        Self {
            database: Mutex::default(),
            hosts: HashMap::new(),
            connects: Mutex::default(),
            panics: AtomicBool::default(),
        }
    }

    /// Refuses every host that is not one of these.
    pub fn to_hosts(hosts: HashMap<String, Arc<FakeDatabase>>) -> Self {
        Self {
            hosts,
            ..Self::refusing()
        }
    }

    pub fn to(database: Arc<FakeDatabase>) -> Self {
        Self {
            database: Mutex::new(Some(database)),
            ..Self::refusing()
        }
    }

    /// From now on connects to another server, or refuses.
    pub fn switch(&self, to: Option<Arc<FakeDatabase>>) {
        *self.database.lock().unwrap() = to;
    }
}

#[async_trait]
impl Connector for FakeConnector {
    async fn connect(&self, cfg: &ConnectionConfig) -> Result<Arc<dyn Database>, DbError> {
        self.connects.lock().unwrap().push(cfg.clone());
        assert!(!self.panics.load(Ordering::SeqCst), "on purpose");
        let of_host = self.hosts.get(&cfg.host).cloned();
        match of_host.or_else(|| self.database.lock().unwrap().clone()) {
            Some(db) => Ok(db),
            None => Err(DbError::Unreachable("No server in tests".into())),
        }
    }
}

/// What a [`FakeDatabase`] answers to a lookup, by what is looked up:
/// `shop.orders` for the relations of a table, `shop.orders: id = 1044` for
/// rows. Anything else gets an empty answer.
pub type Answers<T> = Arc<Mutex<HashMap<String, Result<T, DbError>>>>;

/// What was looked up, as in [`Answers`], and with which time limit.
pub type Lookups = Arc<Mutex<Vec<(String, Option<Duration>)>>>;

fn answer<T: Clone + Default>(answers: &Answers<T>, wanted: &str) -> Result<T, DbError> {
    let answers = answers.lock().unwrap();
    answers
        .get(wanted)
        .cloned()
        .unwrap_or_else(|| Ok(T::default()))
}

/// A database that answers every query with `result` and remembers the SQL
/// it was sent, through sessions too (which also log `START TRANSACTION`,
/// `COMMIT`, `ROLLBACK` and `CLOSE`).
pub struct FakeDatabase {
    info: ServerInfo,
    /// When set, the next that a session is asked to run, commit or roll back
    /// waits until the test ends it.
    pub held: Arc<Mutex<Option<Arc<Held>>>>,
    /// The same for the next `in_transaction`.
    pub probe_held: Arc<Mutex<Option<Arc<Held>>>>,
    pub result: ResultSet,
    /// When set, every query gives one row instead: this name and the SQL. One
    /// with `no_such` in it fails.
    pub echo: Option<String>,
    /// What `table_structure` answers, for every table.
    pub structure: Arc<Mutex<TableStructure>>,
    pub executed: Arc<Mutex<Vec<String>>>,
    /// The lists it was asked for so far: "databases", or "tables of" one.
    pub listed: Arc<Mutex<Vec<String>>>,
    /// Sessions opened so far.
    pub sessions: Arc<Mutex<usize>>,
    /// When set, the next statement a session executes fails with it.
    pub session_error: Arc<Mutex<Option<DbError>>>,
    /// When set, the next change of a row fails with it.
    pub edit_error: Arc<Mutex<Option<DbError>>>,
    /// While set, a change of a row waits, as one that the server does not answer.
    pub edit_waits: AtomicBool,
    /// While set, a change of a row panics.
    pub edit_panics: AtomicBool,
    /// When set, the next session fails to open with it.
    pub open_error: Arc<Mutex<Option<DbError>>>,
    /// When set, the next `in_transaction` check fails with it.
    pub probe_error: Arc<Mutex<Option<DbError>>>,
    /// What sessions report as the server's transaction state. They follow
    /// begin, commit, rollback and the statements they run; a test may set it.
    pub in_transaction: Arc<Mutex<bool>>,
    /// What sessions answer to `current_database`. They don't follow what is
    /// run: a test sets it.
    pub current_database: Arc<Mutex<Result<Option<String>, DbError>>>,
    /// How often that was asked.
    pub database_questions: Arc<Mutex<usize>>,
    /// While set, reading all rows of a query never ends.
    pub reading_hangs: Arc<AtomicBool>,
    /// When set, closing never ends, as with a server that stopped answering.
    pub close_hangs: Arc<AtomicBool>,
    /// How many changes of rows it was sent.
    pub edits: AtomicUsize,
    /// How often the connection itself was closed.
    pub closed: AtomicUsize,
    /// While set, every question panics, and all that is run on a session.
    pub panics: Arc<AtomicBool>,
    /// While set, `in_transaction` panics, as a bug in a driver would.
    pub probe_panics: Arc<AtomicBool>,
    /// While set, closing a session panics.
    pub close_panics: Arc<AtomicBool>,
    /// The answers of `table_relations`.
    pub relations: Answers<TableRelations>,
    /// The answers of `fetch_referenced`.
    pub referenced: Answers<Option<PeekRow>>,
    /// The answers of `fetch_referring`, cut to the limit that was asked.
    pub referring: Answers<ReferringRows>,
    /// The calls of those three so far.
    pub lookups: Lookups,
    /// The tables, columns and foreign keys it has in every database.
    pub schema: Arc<Mutex<Schema>>,
}

impl Default for FakeDatabase {
    fn default() -> Self {
        Self::with_flavor(DriverKind::MariaDb)
    }
}

impl FakeDatabase {
    /// A database of this kind; the default one is MariaDB.
    pub fn with_flavor(flavor: DriverKind) -> Self {
        let version = match flavor {
            DriverKind::MySql => "8.0.36",
            DriverKind::MariaDb => "11.4.5-MariaDB",
            DriverKind::Postgres => "17.2",
        };
        Self {
            info: ServerInfo {
                version: version.into(),
                flavor,
            },
            held: Arc::default(),
            probe_held: Arc::default(),
            result: ResultSet::default(),
            echo: None,
            structure: Arc::new(Mutex::new(TableStructure {
                columns: Vec::new(),
                indexes: Vec::new(),
                ddl: String::new(),
            })),
            executed: Arc::default(),
            listed: Arc::default(),
            sessions: Arc::default(),
            session_error: Arc::default(),
            edit_error: Arc::default(),
            edit_waits: AtomicBool::default(),
            edit_panics: AtomicBool::default(),
            open_error: Arc::default(),
            probe_error: Arc::default(),
            in_transaction: Arc::default(),
            current_database: Arc::new(Mutex::new(Ok(None))),
            database_questions: Arc::default(),
            reading_hangs: Arc::default(),
            close_hangs: Arc::default(),
            edits: AtomicUsize::default(),
            closed: AtomicUsize::default(),
            panics: Arc::default(),
            probe_panics: Arc::default(),
            close_panics: Arc::default(),
            relations: Arc::default(),
            referenced: Arc::default(),
            referring: Arc::default(),
            lookups: Arc::default(),
            schema: Arc::default(),
        }
    }

    fn panic_if(&self) {
        assert!(!self.panics.load(Ordering::SeqCst), "on purpose");
    }

    fn log_lookup(&self, wanted: &str, time_limit: Option<Duration>) {
        self.panic_if();
        let mut lookups = self.lookups.lock().unwrap();
        lookups.push((wanted.into(), time_limit));
    }
}

#[async_trait]
impl Database for FakeDatabase {
    fn server_info(&self) -> &ServerInfo {
        &self.info
    }

    async fn list_databases(&self) -> Result<Vec<String>, DbError> {
        self.panic_if();
        self.listed.lock().unwrap().push("databases".into());
        Ok(Vec::new())
    }

    async fn list_tables(&self, database: &str) -> Result<Vec<TableInfo>, DbError> {
        self.panic_if();
        let what = format!("tables of {database}");
        self.listed.lock().unwrap().push(what);
        let schema = self.schema.lock().unwrap();
        let tables = schema.tables.iter().map(|t| TableInfo {
            name: t.name.clone(),
            kind: t.kind.clone(),
            engine: None,
            rows_estimate: t.rows,
            comment: t.comment.clone(),
        });
        Ok(tables.collect())
    }

    async fn columns(&self, _database: &str) -> Result<Vec<TableColumn>, DbError> {
        self.panic_if();
        let schema = self.schema.lock().unwrap();
        Ok(schema
            .tables
            .iter()
            .flat_map(|t| t.columns.clone())
            .collect())
    }

    async fn table_structure(
        &self,
        _database: &str,
        _table: &str,
    ) -> Result<TableStructure, DbError> {
        self.panic_if();
        Ok(self.structure.lock().unwrap().clone())
    }

    async fn execute(
        &self,
        sql: &str,
        _database: Option<&str>,
        _max_rows: usize,
    ) -> Result<Vec<ResultSet>, DbError> {
        self.panic_if();
        self.executed.lock().unwrap().push(sql.into());
        Ok(vec![result_of(&self.echo, &self.result, sql)?])
    }

    fn select_table_sql(
        &self,
        database: &str,
        table: &str,
        filter: &str,
        order_by: &str,
        limit: usize,
    ) -> String {
        let mut sql = format!("SELECT * FROM {database}.{table}");
        if !filter.trim().is_empty() {
            sql += &format!(" WHERE {filter}");
        }
        if !order_by.trim().is_empty() {
            sql += &format!(" ORDER BY {order_by}");
        }
        sql + &format!(" LIMIT {limit}")
    }

    async fn fetch_row(
        &self,
        _database: &str,
        _table: &str,
        _key: &RowKey,
    ) -> Result<Vec<Cell>, DbError> {
        self.panic_if();
        Err(DbError::NotFound("No rows in tests".into()))
    }

    async fn apply_edit(&self, _edit: &RowEdit) -> Result<u64, DbError> {
        self.edits.fetch_add(1, Ordering::SeqCst);
        std::future::poll_fn(|cx| {
            if self.edit_waits.load(Ordering::SeqCst) {
                cx.waker().wake_by_ref();
                return Poll::Pending;
            }
            Poll::Ready(())
        })
        .await;
        assert!(!self.edit_panics.load(Ordering::SeqCst), "on purpose");
        self.edit_error.lock().unwrap().take().map_or(Ok(1), Err)
    }

    async fn table_properties(&self, _database: &str, _table: &str) -> Result<TableProps, DbError> {
        self.panic_if();
        Ok(TableProps::default())
    }

    async fn count_rows(&self, _database: &str, _table: &str) -> Result<u64, DbError> {
        self.panic_if();
        Ok(self.result.rows.len() as u64)
    }

    async fn foreign_keys(&self, _database: &str) -> Result<Vec<ForeignKey>, DbError> {
        self.panic_if();
        Ok(self.schema.lock().unwrap().foreign_keys.clone())
    }

    async fn fetch_referenced(
        &self,
        database: &str,
        table: &str,
        key: &RowKey,
        time_limit: Option<Duration>,
    ) -> Result<Option<PeekRow>, DbError> {
        let wanted = format!("{database}.{table}: {}", key.label());
        self.log_lookup(&wanted, time_limit);
        answer(&self.referenced, &wanted)
    }

    async fn table_relations(
        &self,
        database: &str,
        table: &str,
        time_limit: Duration,
    ) -> Result<TableRelations, DbError> {
        let wanted = format!("{database}.{table}");
        self.log_lookup(&wanted, Some(time_limit));
        answer(&self.relations, &wanted)
    }

    async fn fetch_referring(
        &self,
        database: &str,
        table: &str,
        key: &RowKey,
        limit: usize,
        time_limit: Duration,
    ) -> Result<ReferringRows, DbError> {
        let wanted = format!("{database}.{table}: {}", key.label());
        self.log_lookup(&wanted, Some(time_limit));
        let mut found = answer(&self.referring, &wanted)?;
        found.truncated |= found.rows.len() > limit;
        found.rows.truncate(limit);
        Ok(found)
    }

    async fn close(&self) -> Result<(), DbError> {
        self.closed.fetch_add(1, Ordering::SeqCst);
        hang_if(&self.close_hangs).await;
        Ok(())
    }

    async fn open_session(&self) -> Result<Arc<dyn Session>, DbError> {
        if let Some(e) = self.open_error.lock().unwrap().take() {
            return Err(e);
        }
        *self.sessions.lock().unwrap() += 1;
        Ok(Arc::new(FakeSession {
            dialect: self.info.flavor.dialect(),
            result: self.result.clone(),
            echo: self.echo.clone(),
            executed: self.executed.clone(),
            held: self.held.clone(),
            probe_held: self.probe_held.clone(),
            error: self.session_error.clone(),
            probe_error: self.probe_error.clone(),
            in_transaction: self.in_transaction.clone(),
            current_database: self.current_database.clone(),
            database_questions: self.database_questions.clone(),
            reading_hangs: self.reading_hangs.clone(),
            close_hangs: self.close_hangs.clone(),
            panics: self.panics.clone(),
            probe_panics: self.probe_panics.clone(),
            close_panics: self.close_panics.clone(),
        }))
    }
}

/// A session of a [`FakeDatabase`].
struct FakeSession {
    dialect: Dialect,
    result: ResultSet,
    echo: Option<String>,
    executed: Arc<Mutex<Vec<String>>>,
    held: Arc<Mutex<Option<Arc<Held>>>>,
    probe_held: Arc<Mutex<Option<Arc<Held>>>>,
    error: Arc<Mutex<Option<DbError>>>,
    probe_error: Arc<Mutex<Option<DbError>>>,
    in_transaction: Arc<Mutex<bool>>,
    current_database: Arc<Mutex<Result<Option<String>, DbError>>>,
    database_questions: Arc<Mutex<usize>>,
    reading_hangs: Arc<AtomicBool>,
    close_hangs: Arc<AtomicBool>,
    panics: Arc<AtomicBool>,
    probe_panics: Arc<AtomicBool>,
    close_panics: Arc<AtomicBool>,
}

/// How something ends that a session was slow with.
#[derive(Clone, Debug)]
pub enum HeldEnd {
    /// As it would have at once.
    Runs,
    Fails(DbError),
    Panics,
}

/// Something that a session is slow with, until the test ends it.
#[derive(Default)]
pub struct Held(Mutex<(Option<HeldEnd>, Option<Waker>)>);

impl Held {
    pub fn end(&self, how: HeldEnd) {
        let waker = {
            let mut held = self.0.lock().unwrap();
            held.0 = Some(how);
            held.1.take()
        };
        if let Some(waker) = waker {
            waker.wake();
        }
    }

    async fn wait(&self) -> Result<(), DbError> {
        let how = std::future::poll_fn(|cx| {
            let mut held = self.0.lock().unwrap();
            if let Some(how) = held.0.take() {
                return Poll::Ready(how);
            }
            held.1 = Some(cx.waker().clone());
            Poll::Pending
        });
        match how.await {
            HeldEnd::Runs => Ok(()),
            HeldEnd::Fails(e) => Err(e),
            HeldEnd::Panics => panic!("on purpose"),
        }
    }
}

async fn wait_if_held(held: &Mutex<Option<Arc<Held>>>) -> Result<(), DbError> {
    let held = held.lock().unwrap().take();
    match held {
        Some(held) => held.wait().await,
        None => Ok(()),
    }
}

/// See [`FakeDatabase::echo`].
fn result_of(echo: &Option<String>, result: &ResultSet, sql: &str) -> Result<ResultSet, DbError> {
    let Some(name) = echo else {
        return Ok(result.clone());
    };
    if sql.contains("no_such") {
        return Err(DbError::Other("no such column".into()));
    }
    Ok(ResultSet {
        columns: vec![column_meta("server", "text"), column_meta("sql", "text")],
        rows: vec![vec![Cell::Text(name.clone()), Cell::Text(sql.into())]].into(),
        ..ResultSet::default()
    })
}

async fn hang_if(hangs: &AtomicBool) {
    if hangs.load(Ordering::SeqCst) {
        std::future::pending::<()>().await;
    }
}

impl FakeSession {
    fn log(&self, sql: &str) -> Result<(), DbError> {
        let panics = self.panics.load(Ordering::SeqCst) && sql != "CLOSE";
        assert!(!panics, "on purpose");
        if let Some(e) = self.error.lock().unwrap().take() {
            return Err(e);
        }
        self.executed.lock().unwrap().push(sql.into());
        Ok(())
    }

    fn log_again(&self, sql: &str) -> Result<(), DbError> {
        if *self.in_transaction.lock().unwrap() {
            return Err(DbError::Other(IN_TRANSACTION.into()));
        }
        self.log(&format!("again: {sql}"))
    }

    fn set_in_transaction(&self, open: bool) {
        *self.in_transaction.lock().unwrap() = open;
    }
}

#[async_trait]
impl Session for FakeSession {
    async fn run(
        &self,
        sql: &str,
        _database: Option<&str>,
        _max_rows: usize,
        first: &FirstRows,
    ) -> Result<Vec<ResultSet>, DbError> {
        wait_if_held(&self.held).await?;
        self.log(sql)?;
        for range in sql::split_statements(self.dialect, sql) {
            match sql::transaction_effect(self.dialect, &sql[range]) {
                TxEffect::Begin => self.set_in_transaction(true),
                TxEffect::Commit | TxEffect::Rollback | TxEffect::ImplicitCommit => {
                    self.set_in_transaction(false);
                }
                TxEffect::None | TxEffect::Standalone => {}
            }
        }
        let result = result_of(&self.echo, &self.result, sql)?;
        let rows: Vec<Vec<Cell>> =
            with_off_ui(|off| result.rows.iter(off).map(<[Cell]>::to_vec).collect());
        for n in 1..=rows.len() {
            first.offer(Instant::now(), &result.columns, &rows[..n]);
        }
        Ok(vec![result])
    }

    async fn run_again(
        &self,
        sql: &str,
        _database: Option<&str>,
        _max_rows: usize,
    ) -> Result<Vec<ResultSet>, DbError> {
        wait_if_held(&self.held).await?;
        self.log_again(sql)?;
        Ok(vec![self.result.clone()])
    }

    async fn read_all(
        &self,
        sql: &str,
        _database: Option<&str>,
        sink: &mut dyn RowSink,
    ) -> Result<(), DbError> {
        wait_if_held(&self.held).await?;
        self.log_again(sql)?;
        hang_if(&self.reading_hangs).await;
        sink.rows(&self.result)
            .map_err(|e| DbError::Other(e.to_string()))
    }

    async fn begin(&self) -> Result<(), DbError> {
        self.log("START TRANSACTION")?;
        self.set_in_transaction(true);
        Ok(())
    }

    async fn commit(&self) -> Result<(), DbError> {
        wait_if_held(&self.held).await?;
        self.log("COMMIT")?;
        self.set_in_transaction(false);
        Ok(())
    }

    async fn rollback(&self) -> Result<(), DbError> {
        wait_if_held(&self.held).await?;
        self.log("ROLLBACK")?;
        self.set_in_transaction(false);
        Ok(())
    }

    async fn in_transaction(&self) -> Result<bool, DbError> {
        wait_if_held(&self.probe_held).await?;
        assert!(!self.probe_panics.load(Ordering::SeqCst), "on purpose");
        if let Some(e) = self.probe_error.lock().unwrap().take() {
            return Err(e);
        }
        Ok(*self.in_transaction.lock().unwrap())
    }

    async fn current_database(&self) -> Result<Option<String>, DbError> {
        *self.database_questions.lock().unwrap() += 1;
        self.current_database.lock().unwrap().clone()
    }

    async fn close(&self) -> Result<(), DbError> {
        hang_if(&self.close_hangs).await;
        assert!(!self.close_panics.load(Ordering::SeqCst), "on purpose");
        self.log("CLOSE")?;
        self.set_in_transaction(false);
        Ok(())
    }
}

/// Settings in memory.
#[derive(Default)]
pub struct MemorySettings {
    pub saved: Mutex<Settings>,
}

impl SettingsStore for MemorySettings {
    fn load(&self) -> FoundSettings {
        FoundSettings {
            settings: self.saved.lock().unwrap().clone(),
            problem: None,
        }
    }

    fn save(&self, settings: &Settings) -> Result<Option<String>, ConfigError> {
        *self.saved.lock().unwrap() = settings.clone();
        Ok(None)
    }
}

/// A place with at most one release. A download writes nothing: it only
/// counts as done.
#[derive(Default)]
pub struct FakeReleases {
    /// When set, checking is blocked.
    pub blocked: Mutex<Option<Blocked>>,
    /// The newest release; without one the answer is `NoRelease`.
    pub release: Mutex<Option<Release>>,
    /// When set, `latest` fails with it.
    pub latest_error: Mutex<Option<UpdateError>>,
    /// When set, `fetch` fails with it.
    pub fetch_error: Mutex<Option<UpdateError>>,
    /// How often `latest` was asked.
    pub checks: Mutex<usize>,
    /// Where each download went.
    pub fetched: Mutex<Vec<PathBuf>>,
}

impl FakeReleases {
    pub fn offering(release: Release) -> Self {
        Self {
            release: Mutex::new(Some(release)),
            ..Self::default()
        }
    }
}

impl ReleaseSource for FakeReleases {
    fn ready(&self) -> Result<(), Blocked> {
        self.blocked.lock().unwrap().clone().map_or(Ok(()), Err)
    }

    fn latest(&self) -> Result<Release, UpdateError> {
        *self.checks.lock().unwrap() += 1;
        if let Some(e) = self.latest_error.lock().unwrap().clone() {
            return Err(e);
        }
        let release = self.release.lock().unwrap().clone();
        release.ok_or(UpdateError::NoRelease)
    }

    fn fetch(&self, release: &Release, to: &Path, progress: &Progress) -> Result<(), UpdateError> {
        self.fetched.lock().unwrap().push(to.into());
        if let Some(e) = self.fetch_error.lock().unwrap().clone() {
            return Err(e);
        }
        if progress.is_cancelled() {
            return Err(UpdateError::Cancelled);
        }
        progress.add(release.size);
        Ok(())
    }
}

/// A call to a [`FakeInstaller`] that does something.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InstallerCall {
    Begin,
    Stage,
    Install,
    Relaunch,
    CleanUp,
}

/// An installer that only remembers what it was asked.
#[derive(Default)]
pub struct FakeInstaller {
    /// When set, this copy cannot be replaced.
    pub blocked: Mutex<Option<Blocked>>,
    /// The version that is staged.
    pub staged: Mutex<Option<Version>>,
    /// When set, this call fails with the error, every time.
    pub failing: Mutex<Option<(InstallerCall, UpdateError)>>,
    /// When set, `stage` cancels this: the user presses Cancel meanwhile.
    pub cancel_in_stage: Mutex<Option<Arc<Progress>>>,
    /// The calls so far, failed ones included.
    pub calls: Mutex<Vec<InstallerCall>>,
}

impl FakeInstaller {
    pub fn blocked(blocked: Blocked) -> Self {
        Self {
            blocked: Mutex::new(Some(blocked)),
            ..Self::default()
        }
    }

    pub fn failing(call: InstallerCall, error: UpdateError) -> Self {
        Self {
            failing: Mutex::new(Some((call, error))),
            ..Self::default()
        }
    }

    fn call(&self, call: InstallerCall) -> Result<(), UpdateError> {
        self.calls.lock().unwrap().push(call);
        match &*self.failing.lock().unwrap() {
            Some((failing, e)) if *failing == call => Err(e.clone()),
            _ => Ok(()),
        }
    }
}

impl Installer for FakeInstaller {
    fn ready(&self) -> Result<(), Blocked> {
        self.blocked.lock().unwrap().clone().map_or(Ok(()), Err)
    }

    fn begin(&self, release: &Release) -> Result<PathBuf, UpdateError> {
        self.call(InstallerCall::Begin)?;
        Ok(Path::new("work").join(&release.file))
    }

    fn stage(&self, release: &Release) -> Result<(), UpdateError> {
        self.call(InstallerCall::Stage)?;
        if let Some(progress) = &*self.cancel_in_stage.lock().unwrap() {
            progress.cancel();
        }
        *self.staged.lock().unwrap() = Some(release.version);
        Ok(())
    }

    fn staged(&self) -> Option<Version> {
        *self.staged.lock().unwrap()
    }

    fn install(&self) -> Result<Version, UpdateError> {
        self.call(InstallerCall::Install)?;
        let staged = self.staged.lock().unwrap().take();
        staged.ok_or_else(|| UpdateError::Install("Nothing is staged".into()))
    }

    fn relaunch(&self) -> Result<(), UpdateError> {
        self.call(InstallerCall::Relaunch)
    }

    fn clean_up(&self) {
        // Has no result, so `failing` does not apply.
        self.calls.lock().unwrap().push(InstallerCall::CleanUp);
        *self.staged.lock().unwrap() = None;
    }
}
