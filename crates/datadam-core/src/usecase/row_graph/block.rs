//! What the drawing shows: its blocks, what is in them from top to bottom, and
//! the lines between them.

use std::sync::Arc;
use std::time::Duration;

use crate::domain::{Cell, ColumnMeta, ReferringRows, RowKey};

use super::LookupError;

/// Columns a row block shows until all of them are asked for.
pub const COLUMNS: usize = 8;

/// Stays the same as long as the graph is there, also when it is folded in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BlockId(pub(super) usize);

/// Which way a block grew from the row the drawing started with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Start,
    Left,
    Right,
}

#[derive(Clone, Debug)]
pub struct Block {
    pub id: BlockId,
    pub side: Side,
    /// The block it was opened from.
    pub parent: Option<BlockId>,
    pub database: String,
    pub table: String,
    /// The table's name, with its database when the starting row is in another.
    pub label: String,
    pub status: Status,
    pub content: Content,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    Loading,
    Ready,
    /// There is no row with the key that led here.
    Missing(RowKey),
    /// The value of the key is not one that can be looked up.
    BinaryKey,
    /// The rows were read without this column of the key.
    NoColumn(String),
    Failed(Failure),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    pub error: LookupError,
    /// The time the lookup was given.
    pub time_limit: Duration,
    /// The lookup was the one for the rows of a list, not for a table's keys.
    pub of_list: bool,
}

#[derive(Clone, Debug)]
pub enum Content {
    Row(RowContent),
    List(ListContent),
    /// Tables without rows that refer to the parent.
    Empty(Vec<String>),
}

/// One row of a table.
#[derive(Clone, Debug)]
pub struct RowContent {
    pub(super) row: Option<Arc<RowData>>,
    /// The columns in the order to show them.
    pub(super) fields: Vec<(usize, FieldKind)>,
    pub(super) all: bool,
    /// Its relations are shown.
    pub open: bool,
    /// How many "Show 20 more" adds; 0 when all relations are there.
    pub more_relations: usize,
    /// It is open and its table has no foreign keys, nor any that refer to it.
    pub(super) no_keys: bool,
    pub(super) key: Option<RowKey>,
}

#[derive(Debug)]
pub(super) struct RowData {
    pub columns: Vec<ColumnMeta>,
    pub cells: Vec<Cell>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldKind {
    PrimaryKey,
    ForeignKey,
    Plain,
}

#[derive(Clone, Copy, Debug)]
pub struct Field<'a> {
    pub column: &'a ColumnMeta,
    pub cell: &'a Cell,
    pub kind: FieldKind,
}

/// The rows of a table that refer to one row.
#[derive(Clone, Debug)]
pub struct ListContent {
    /// The columns of the foreign key that refers to that row.
    pub key_columns: Vec<String>,
    pub(super) rows: Option<Arc<ReferringRows>>,
    /// The columns of a line in the order to show them.
    pub(super) order: Vec<usize>,
    pub(super) lines: Vec<LineState>,
    pub(super) key: Option<RowKey>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LineState {
    /// The block that was opened from this line.
    pub opened: Option<BlockId>,
    /// The block elsewhere in the drawing that is this row.
    pub marked: Option<BlockId>,
}

/// What is in a block below its header, from top to bottom. The layout counts
/// these, so a view that draws exactly these fits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    /// A column of a row, see [`RowContent::field`].
    Field(usize),
    /// "Show all 40 columns", or "Show fewer" when they are all there.
    Columns,
    /// A line of a list, see [`ListContent::line`].
    Line(usize),
    /// "Show more"
    ShowMore,
    /// "Open table to see all"
    OpenTable,
    Spinner,
    /// See [`Block::message`]; it may need more than one line.
    Message,
    /// "Try again"
    Retry,
    /// "Show 20 more"
    MoreRelations,
}

/// A line in the drawing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link {
    pub from: End,
    /// The row that is referred to, where the arrow is.
    pub to: End,
    /// The columns of the foreign key. Empty when the line is no relation by
    /// itself and has no arrow: from a row to its line in a list, or from the
    /// block with the tables without rows.
    pub columns: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct End {
    pub block: BlockId,
    /// The line of a list block it ends at.
    pub line: Option<usize>,
}

impl End {
    pub(super) fn block(block: BlockId) -> Self {
        Self { block, line: None }
    }
}

impl Block {
    pub fn parts(&self) -> Vec<Part> {
        let mut parts = Vec::new();
        match &self.content {
            Content::Row(row) => {
                parts.extend((0..row.shown()).map(Part::Field));
                if row.fields.len() > COLUMNS {
                    parts.push(Part::Columns);
                }
            }
            Content::List(list) => {
                parts.extend((0..list.lines.len()).map(Part::Line));
                // Without the keys of the table there are no lines yet.
                if self.status == Status::Ready
                    && let Some(rows) = &list.rows
                {
                    if list.lines.len() < rows.rows.len() {
                        parts.push(Part::ShowMore);
                    } else if rows.truncated {
                        parts.push(Part::OpenTable);
                    }
                }
            }
            Content::Empty(_) => {}
        }
        if self.message().is_some() {
            parts.push(Part::Message);
        }
        match self.status {
            Status::Loading => parts.push(Part::Spinner),
            Status::Failed(_) => parts.push(Part::Retry),
            _ => {}
        }
        if let Content::Row(row) = &self.content
            && row.more_relations > 0
        {
            parts.push(Part::MoreRelations);
        }
        parts
    }

    /// The text of [`Part::Message`].
    pub fn message(&self) -> Option<String> {
        match &self.status {
            Status::Missing(key) => {
                return Some(format!("No row in {} with {}", self.label, key.label()));
            }
            Status::BinaryKey => return Some("Binary keys are not supported yet".into()),
            Status::NoColumn(name) => {
                return Some(format!(
                    "Column {name} was not read, so it has no value here"
                ));
            }
            Status::Failed(failure) => return Some(failure.message()),
            Status::Loading | Status::Ready => {}
        }
        match &self.content {
            Content::Row(row) if row.no_keys => {
                Some("No foreign keys to or from this table".into())
            }
            Content::Empty(tables) => Some(format!("No rows in: {}", tables.join(", "))),
            Content::Row(_) | Content::List(_) => None,
        }
    }

    /// The columns that may lack an index: those of a list whose rows took
    /// longer than the time limit.
    pub fn slow_key(&self) -> Option<&[String]> {
        match (&self.status, &self.content) {
            (Status::Failed(failure), Content::List(list))
                if failure.of_list && failure.error == LookupError::TimedOut =>
            {
                Some(&list.key_columns)
            }
            _ => None,
        }
    }

    /// What its table is filtered on by "Open table": the row, or the foreign
    /// key of a list. `None` when there is no key that can be written down.
    pub fn filter(&self) -> Option<&RowKey> {
        match &self.content {
            Content::Row(row) => row.key.as_ref(),
            Content::List(list) => list.key.as_ref(),
            Content::Empty(_) => None,
        }
    }
}

impl Failure {
    fn message(&self) -> String {
        match &self.error {
            LookupError::TimedOut => {
                format!("Took longer than {} seconds.", self.time_limit.as_secs())
            }
            LookupError::Failed(message) => message.clone(),
        }
    }
}

impl RowContent {
    /// How many columns there are, shown or not.
    pub fn columns(&self) -> usize {
        self.fields.len()
    }

    pub fn shows_all(&self) -> bool {
        self.all
    }

    fn shown(&self) -> usize {
        let limit = if self.all { usize::MAX } else { COLUMNS };
        self.fields.len().min(limit)
    }

    pub fn field(&self, field: usize) -> Option<Field<'_>> {
        let row = self.row.as_ref()?;
        let &(i, kind) = self.fields.get(field)?;
        Some(Field {
            column: row.columns.get(i)?,
            cell: row.cells.get(i)?,
            kind,
        })
    }
}

impl ListContent {
    /// `12 rows`, `1 row` or `50+ rows`; `None` while they are not there.
    pub fn count(&self) -> Option<String> {
        let rows = self.rows.as_ref()?;
        let more = if rows.truncated { "+" } else { "" };
        Some(match rows.rows.len() {
            1 if !rows.truncated => "1 row".into(),
            n => format!("{n}{more} rows"),
        })
    }

    /// The values of a line: the primary key, then the other columns, without
    /// the foreign key that led here. As many as fit are for the view to show.
    pub fn line(&self, line: usize) -> impl Iterator<Item = (&ColumnMeta, &Cell)> {
        let rows = self.rows.as_deref();
        self.order.iter().filter_map(move |&i| {
            let rows = rows?;
            Some((rows.columns.get(i)?, rows.rows.get(line)?.get(i)?))
        })
    }

    pub fn line_state(&self, line: usize) -> LineState {
        self.lines.get(line).copied().unwrap_or_default()
    }
}
