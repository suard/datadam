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
            RowEdit::Update {
                database,
                table,
                key,
                ..
            } => format!("Updated {database}.{table} row {}", key.label()),
            RowEdit::Insert {
                database, table, ..
            } => format!("Added a row to {database}.{table}"),
            RowEdit::Delete {
                database,
                table,
                key,
            } => format!("Deleted {database}.{table} row {}", key.label()),
        }
    }
}
