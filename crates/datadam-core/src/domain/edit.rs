//! Row edits from the row editor: driver-neutral descriptions of an UPDATE,
//! INSERT or DELETE of a single row. Drivers turn them into SQL.

/// A value to write. Everything goes as text; the server converts it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EditValue {
    Null,
    Text(String),
}

/// Identifies one row by its primary key: key column → value as text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RowKey(pub Vec<(String, String)>);

impl RowKey {
    /// `id = 42` or `a = 1, b = x`, for messages.
    pub fn label(&self) -> String {
        self.0
            .iter()
            .map(|(c, v)| format!("{c} = {v}"))
            .collect::<Vec<_>>()
            .join(", ")
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RowEdit {
    Update {
        database: String,
        table: String,
        key: RowKey,
        set: Vec<(String, EditValue)>,
    },
    Insert {
        database: String,
        table: String,
        values: Vec<(String, EditValue)>,
    },
    Delete {
        database: String,
        table: String,
        key: RowKey,
    },
}

impl RowEdit {
    /// Past-tense summary for the log and toasts.
    pub fn describe(&self) -> String {
        match self {
            RowEdit::Update { key, .. } => format!("Updated row {}", key.label()),
            RowEdit::Insert { .. } => "Added a row".into(),
            RowEdit::Delete { key, .. } => format!("Deleted row {}", key.label()),
        }
    }

    /// The database (or schema) and the table that it changes.
    pub fn table(&self) -> (&str, &str) {
        let (RowEdit::Update {
            database, table, ..
        }
        | RowEdit::Insert {
            database, table, ..
        }
        | RowEdit::Delete {
            database, table, ..
        }) = self;
        (database, table)
    }
}
