//! What the UI asks the worker, and what it answers.

use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;

use datadam_core::domain::failure::Failure;
use datadam_core::domain::{
    AppConfig, Cell, FirstRows, ForeignKey, PeekRow, RowEdit, RowKey, Rows, Schema, Script,
    ServerInfo, Settings, Sort, TableInfo, TableProps, TableStructure,
};
use datadam_core::domain::{ConnId, ConnectionConfig, ConnectionMode, Dialect};
use datadam_core::domain::{NotSavable, QueryChange, QueryChanged, SavedQuery};
use datadam_core::domain::{Progress, Release, Version};
use datadam_core::error::{DbError, OpenError, SecretError, UpdateError};
use datadam_core::usecase::complete::TableClause;
use datadam_core::usecase::export_all::{ExportJob, Exported};
use datadam_core::usecase::row_graph::{Answer, Lookup};

use crate::{Analysis, ChangeFailed, LoadedExport, Pick, Results, Saved, TabId, TextOf};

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
    /// Opens the file with the licenses in another program.
    OpenLicenses,
    /// Reads all saved queries. `number` comes back with the answer, which there
    /// always is, as with the next two.
    ListQueries {
        number: u64,
    },
    /// Whether SQL may be saved: it has to read only, in each of `dialects`.
    CheckQuery {
        number: u64,
        sql: Arc<String>,
        dialects: Vec<Dialect>,
    },
    /// Changes the saved queries, one at a time and in this order.
    ChangeQuery {
        number: u64,
        change: QueryChange,
        /// The dialects in which its SQL has to read only, such as that of the tab.
        /// Empty for what has no SQL.
        check: Vec<Dialect>,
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
    LicensesOpened(Result<(), OpenError>),
    Queries {
        number: u64,
        result: Result<Arc<Vec<SavedQuery>>, String>,
    },
    QueryChecked {
        number: u64,
        result: Result<(), NotSavable>,
    },
    /// After an `Ok` it is on the disk.
    QueryChanged {
        number: u64,
        result: Result<QueryChanged, ChangeFailed>,
    },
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
