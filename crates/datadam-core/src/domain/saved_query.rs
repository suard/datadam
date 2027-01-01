//! A query that the user saved under a name. The rules are in
//! [`crate::usecase::saved_queries`].

use serde::{Deserialize, Serialize};
use thiserror::Error;

use super::{ConnId, DriverKind};

pub type QueryId = u64;

/// How long the SQL of a saved query may be, in bytes.
pub const MAX_SAVED_SQL: usize = 1024 * 1024;

/// How long its name may be, in characters.
pub const MAX_QUERY_NAME: usize = 100;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedQuery {
    pub id: QueryId,
    pub name: String,
    pub conn: ConnId,
    /// The last name that is known of the connection: it can be deleted, or be one
    /// that this window does not know.
    pub conn_name: String,
    pub driver: DriverKind,
    /// The connection was deleted, and the query was kept.
    #[serde(default)]
    pub conn_deleted: bool,
    #[serde(default)]
    pub database: Option<String>,
    pub sql: String,
    /// Goes up with each change of the name, text, connection or database.
    pub change: u64,
    /// Higher is later. A count, not a clock.
    pub opened: u64,
}

/// Where a query belongs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueryHome {
    pub conn: ConnId,
    pub conn_name: String,
    pub driver: DriverKind,
    pub database: Option<String>,
}

/// A change of the saved queries. Each changes only what it names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum QueryChange {
    Add {
        name: String,
        home: QueryHome,
        sql: String,
        /// The query that has this name already, and that may go. The new one gets
        /// its id.
        replace: Option<QueryId>,
    },
    Update {
        id: QueryId,
        /// The [`SavedQuery::change`] that this tab knows. `None` replaces whatever
        /// is there.
        seen: Option<u64>,
        sql: String,
        /// `None` leaves the connection and the database as they are.
        home: Option<QueryHome>,
    },
    Rename {
        id: QueryId,
        name: String,
    },
    Delete {
        id: QueryId,
    },
    Opened {
        id: QueryId,
    },
    ConnectionDeleted {
        conn: ConnId,
        /// What it was called.
        name: String,
        /// Keep its queries.
        keep: bool,
    },
}

impl QueryChange {
    /// The SQL that it saves, if any.
    pub fn sql(&self) -> Option<&str> {
        match self {
            QueryChange::Add { sql, .. } | QueryChange::Update { sql, .. } => Some(sql),
            _ => None,
        }
    }
}

/// What came of a change.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct QueryChanged {
    /// The query as it is now. `None` for what is not about one that is left.
    pub query: Option<SavedQuery>,
    /// Where the file is kept that could not be read.
    pub set_aside: Option<String>,
}

/// Why a change was not made.
#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub enum QueryRefused {
    #[error("A name has 1 to {MAX_QUERY_NAME} characters")]
    BadName,
    /// This query on the same connection has the name.
    #[error("Another saved query of this connection has this name")]
    NameTaken(QueryId),
    #[error("The saved query was changed elsewhere")]
    ChangedElsewhere,
    #[error("The saved query was deleted elsewhere")]
    Gone,
}

/// Why SQL cannot be saved.
#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub enum NotSavable {
    #[error("There is no statement to save")]
    Empty,
    #[error("The text is larger than 1 MB")]
    TooLarge,
    /// The start of the first statement that does more than read.
    #[error("Only SQL that reads can be saved, and this does more: {statement}")]
    Writes { statement: String },
}
