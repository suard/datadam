//! Ports: the traits the use cases and the app need from the outside world.
//! They take and return domain types, never driver or UI types. Adapters
//! implement them; `main.rs` picks the adapters and hands them over.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;

use crate::domain::{
    AppConfig, Blocked, Cell, ConnId, ConnectionConfig, FirstRows, ForeignKey, FoundSettings,
    PeekRow, Progress, QueryChange, QueryChanged, ReferringRows, Release, ResultSet, RowEdit,
    RowKey, SavedQuery, ServerInfo, Settings, TableColumn, TableInfo, TableProps, TableRelations,
    TableStructure, Version,
};
use crate::error::{
    ConfigError, DbError, ExportError, OpenError, QueryError, SecretError, UpdateError,
};

/// An open connection to a database server.
#[async_trait]
pub trait Database: Send + Sync {
    fn server_info(&self) -> &ServerInfo;

    async fn list_databases(&self) -> Result<Vec<String>, DbError>;
    async fn list_tables(&self, database: &str) -> Result<Vec<TableInfo>, DbError>;
    async fn table_structure(&self, database: &str, table: &str)
    -> Result<TableStructure, DbError>;

    /// Executes one or more (`;`-separated) statements.
    /// `database`, if given, is set as the default schema first.
    async fn execute(
        &self,
        sql: &str,
        database: Option<&str>,
        max_rows: usize,
    ) -> Result<Vec<ResultSet>, DbError>;

    /// Builds a SELECT for a table's data viewer.
    fn select_table_sql(
        &self,
        database: &str,
        table: &str,
        filter: &str,
        order_by: &str,
        limit: usize,
    ) -> String;

    /// Loads one row by its primary key, without truncating long values.
    /// Fails when no row or more than one row matches.
    async fn fetch_row(
        &self,
        database: &str,
        table: &str,
        key: &RowKey,
    ) -> Result<Vec<Cell>, DbError>;

    /// Runs one row edit and returns the number of affected rows. An UPDATE
    /// or DELETE whose row no longer exists is an error.
    async fn apply_edit(&self, edit: &RowEdit) -> Result<u64, DbError>;

    /// Properties of one table or view (sizes, engine, dates, …).
    async fn table_properties(&self, database: &str, table: &str) -> Result<TableProps, DbError>;

    /// The exact number of rows (`SELECT COUNT(*)`); slow on big tables.
    async fn count_rows(&self, database: &str, table: &str) -> Result<u64, DbError>;

    /// All foreign keys declared in a database.
    async fn foreign_keys(&self, database: &str) -> Result<Vec<ForeignKey>, DbError>;

    /// The columns of all tables and views of a database, those of one table in
    /// its order.
    async fn columns(&self, database: &str) -> Result<Vec<TableColumn>, DbError>;

    /// The row `key` refers to, with its columns; `None` when no row matches.
    /// Long values are cut like in the result grid. With a time limit it
    /// ends as [`Self::fetch_referring`] does.
    async fn fetch_referenced(
        &self,
        database: &str,
        table: &str,
        key: &RowKey,
        time_limit: Option<Duration>,
    ) -> Result<Option<PeekRow>, DbError>;

    /// The primary key of a table, the foreign keys it declares and those
    /// that refer to it, also from other databases. A view has none. The
    /// time limit is as with [`Self::fetch_referring`].
    async fn table_relations(
        &self,
        database: &str,
        table: &str,
        time_limit: Duration,
    ) -> Result<TableRelations, DbError>;

    /// The rows of `table` whose columns have the values of `key`, at most
    /// `limit`. Long values are cut like in the result grid.
    ///
    /// The server itself stops a statement that takes longer than
    /// `time_limit`, waiting for a lock included; the error is then
    /// [`DbError::TimedOut`]. No later statement keeps that limit.
    async fn fetch_referring(
        &self,
        database: &str,
        table: &str,
        key: &RowKey,
        limit: usize,
        time_limit: Duration,
    ) -> Result<ReferringRows, DbError>;

    async fn close(&self) -> Result<(), DbError>;

    /// Opens a [`Session`]: a connection of its own, for a SQL tab.
    async fn open_session(&self) -> Result<Arc<dyn Session>, DbError>;
}

/// Takes the rows of a query that is read in parts.
pub trait RowSink: Send {
    /// The next rows. It comes at least once, also when there are none.
    fn rows(&mut self, part: &ResultSet) -> Result<(), ExportError>;
}

/// Rows in one part for a [`RowSink`].
pub const PART: usize = 1_000;

/// Why [`Session::run_again`] did not give rows.
pub const CHANGES_SOMETHING: &str = "This query changes something, perhaps in a view or a function, \
                                     so it does not run a second time.";
/// Why [`Session::run_again`] did not start.
pub const IN_TRANSACTION: &str =
    "A transaction is open, so the query did not run again. Commit or roll back first.";

/// One connection of its own that stays open between runs, so session
/// settings and a transaction carry over from one run to the next. The other
/// [`Database`] calls borrow any connection and keep nothing.
#[async_trait]
pub trait Session: Send + Sync {
    /// Executes one or more (`;`-separated) statements, as
    /// [`Database::execute`] does. The first result with rows is offered to
    /// `first` while it comes in.
    async fn run(
        &self,
        sql: &str,
        database: Option<&str>,
        max_rows: usize,
        first: &FirstRows,
    ) -> Result<Vec<ResultSet>, DbError>;

    /// [`Self::run`] for who only wants the whole result.
    async fn execute(
        &self,
        sql: &str,
        database: Option<&str>,
        max_rows: usize,
    ) -> Result<Vec<ResultSet>, DbError> {
        self.run(sql, database, max_rows, &FirstRows::default())
            .await
    }

    /// Runs one query again, for more of its rows than [`Self::run`] gave. It
    /// must not do anything a second time, also when that does not show in its
    /// text (a view can call a function that writes). So it has a read-only
    /// transaction of its own, in which the server refuses that: the error is
    /// then [`crate::error::OnlyOnce`]. It leaves the session as it was. In a
    /// transaction that is open already it does not run: [`IN_TRANSACTION`].
    async fn run_again(
        &self,
        sql: &str,
        database: Option<&str>,
        max_rows: usize,
    ) -> Result<Vec<ResultSet>, DbError>;

    /// As [`Self::run_again`], but gives all rows to `sink`, with whole values.
    /// An error of the sink ends it.
    async fn read_all(
        &self,
        sql: &str,
        database: Option<&str>,
        sink: &mut dyn RowSink,
    ) -> Result<(), DbError>;

    /// `START TRANSACTION`.
    async fn begin(&self) -> Result<(), DbError>;
    async fn commit(&self) -> Result<(), DbError>;
    async fn rollback(&self) -> Result<(), DbError>;

    /// Whether the server has a transaction open on this session, as it
    /// says itself. Also a cheap check that the session still works.
    async fn in_transaction(&self) -> Result<bool, DbError>;

    /// The database this session is in now, also after a typed `USE`. For
    /// PostgreSQL the schema that new tables go in. `None` without any. The
    /// user's next statement sees nothing of this question.
    async fn current_database(&self) -> Result<Option<String>, DbError>;

    /// Rolls back what is still open and closes the connection. A query that
    /// nobody waits for any more, because its call was dropped, ends on the
    /// server too, and does not go on to its last row.
    async fn close(&self) -> Result<(), DbError>;
}

/// Opens a [`Database`] for a saved connection.
#[async_trait]
pub trait Connector: Send + Sync {
    async fn connect(&self, cfg: &ConnectionConfig) -> Result<Arc<dyn Database>, DbError>;
}

/// Where saved passwords live: in the OS keychain, or encrypted with a key
/// that is there. Calls may block (and show an OS prompt), so
/// they are made off the UI thread.
pub trait SecretStore: Send + Sync {
    /// The saved password. An empty one means that the account is known to have
    /// no password; `None` means that nothing is known.
    fn get(&self, id: ConnId) -> Result<Option<String>, SecretError>;
    fn set(&self, id: ConnId, password: &str) -> Result<(), SecretError>;
    /// Removes the saved password; a missing one is fine.
    fn delete(&self, id: ConnId) -> Result<(), SecretError>;
}

/// Where the saved connections live.
pub trait ConfigStore: Send + Sync {
    /// The saved connections; an empty config when there are none or they
    /// can't be read.
    fn load(&self) -> AppConfig;
    fn save(&self, cfg: &AppConfig) -> Result<(), ConfigError>;
    /// Where they are kept, for the log.
    fn location(&self) -> Option<String>;
}

/// Where new versions of Datadam come from. Calls may block, so they are made
/// off the UI thread.
pub trait ReleaseSource: Send + Sync {
    /// Whether it can check at all (a public key, a known platform).
    fn ready(&self) -> Result<(), Blocked>;
    /// The newest published release for this platform. Its signature, its
    /// platform and [`Release::check`] are verified.
    fn latest(&self) -> Result<Release, UpdateError>;
    /// Downloads the release's file to `to`; an `Ok` means size and hash
    /// match.
    fn fetch(&self, release: &Release, to: &Path, progress: &Progress) -> Result<(), UpdateError>;
}

/// Replaces the app on disk with a downloaded release. Calls may block, so
/// they are made off the UI thread.
pub trait Installer: Send + Sync {
    /// Whether this copy of the app can be replaced. Changes nothing.
    fn ready(&self) -> Result<(), Blocked>;
    /// Takes the update lock, empties the work folder, and says where the
    /// download goes. `AlreadyInstalled` when the app on disk is not older.
    /// An `Err` leaves nothing behind.
    fn begin(&self, release: &Release) -> Result<PathBuf, UpdateError>;
    /// Unpacks and checks the download, then makes it the staged version in
    /// one step.
    fn stage(&self, release: &Release) -> Result<(), UpdateError>;
    /// The version that is staged, complete and waiting.
    fn staged(&self) -> Option<Version>;
    /// Swaps the staged version with the app on disk. On `Err` the app on
    /// disk is unchanged.
    fn install(&self) -> Result<Version, UpdateError>;
    /// Starts the app on disk as a new process.
    fn relaunch(&self) -> Result<(), UpdateError>;
    /// Removes everything the updater left behind, unless another Datadam is
    /// updating. After a `begin` on the same thread that did not get to a
    /// staged version, it removes only what that update made.
    fn clean_up(&self);
}

/// The file with the licenses of all software in the app.
pub trait LicenseFile: Send + Sync {
    /// Whether this Datadam has one. One that someone built has none.
    fn is_there(&self) -> bool;
    /// Opens it in the program that the system has for text. May block.
    fn open(&self) -> Result<(), OpenError>;
}

/// Where exports are written. Calls may block, but not for long: they only
/// write to a local file, a part at a time.
pub trait ExportFiles: Send + Sync {
    /// Starts the file at `path`, compressed when its name ends in `.gz`. One
    /// that is there already stays until [`ExportFile::finish`].
    fn create(&self, path: &Path) -> Result<Box<dyn ExportFile>, ExportError>;
}

/// An export that is being written. Dropped before it is finished, it leaves
/// nothing behind.
pub trait ExportFile: Send {
    fn write(&mut self, text: &str) -> Result<(), ExportError>;
    /// Gives the file its name, in one step. The answer is its size in bytes.
    fn finish(self: Box<Self>) -> Result<u64, ExportError>;
}

/// Where the user's settings live. Calls may block, so the app saves off the UI
/// thread and loads before the window opens.
pub trait SettingsStore: Send + Sync {
    /// The saved settings, with the default for what is not there or can't be
    /// read.
    fn load(&self) -> FoundSettings;
    /// Settings that could not be read are not lost: the answer is where they
    /// are now.
    fn save(&self, settings: &Settings) -> Result<Option<String>, ConfigError>;
}

/// Where the saved queries live. Other windows of Datadam use them too, so this
/// reads them again each time. Calls may block.
pub trait QueryStore: Send + Sync {
    /// All of them, or why they can't be read. Changes nothing.
    fn list(&self) -> Result<Vec<SavedQuery>, String>;
    /// Makes one change, by the rules of
    /// [`apply`](crate::usecase::saved_queries::apply), to what is there now. After
    /// an `Ok` it is on the disk, after an `Err` nothing was changed.
    fn change(&self, change: QueryChange) -> Result<QueryChanged, QueryError>;
}

/// The adapters the app runs with.
#[derive(Clone)]
pub struct Ports {
    pub connector: Arc<dyn Connector>,
    pub secrets: Arc<dyn SecretStore>,
    pub config: Arc<dyn ConfigStore>,
    pub releases: Arc<dyn ReleaseSource>,
    pub installer: Arc<dyn Installer>,
    pub settings: Arc<dyn SettingsStore>,
    pub exports: Arc<dyn ExportFiles>,
    pub licenses: Arc<dyn LicenseFile>,
    pub queries: Arc<dyn QueryStore>,
}
