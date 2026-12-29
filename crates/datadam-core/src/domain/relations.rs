//! How a table is related to others by foreign keys, and the rows found by it.

use crate::domain::{Cell, ColumnMeta, ForeignKey};

/// The keys of one table.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TableRelations {
    /// Primary key columns in key order; empty when there is none.
    pub primary_key: Vec<String>,
    /// Foreign keys this table declares.
    pub outgoing: Vec<ForeignKey>,
    /// Foreign keys of any table (also of another database) that refer to it.
    pub incoming: Vec<IncomingKey>,
}

/// A foreign key seen from the table it refers to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IncomingKey {
    /// The database of the table that declares the key.
    pub database: String,
    pub key: ForeignKey,
}

/// Rows found by a foreign key value, in no particular order.
#[derive(Clone, Debug, Default)]
pub struct ReferringRows {
    pub columns: Vec<ColumnMeta>,
    pub rows: Vec<Vec<Cell>>,
    /// There are more than were asked for.
    pub truncated: bool,
}
