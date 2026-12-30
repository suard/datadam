//! The names in one database, as the SQL editor suggests them.

use std::collections::HashMap;

use crate::domain::{Bin, ForeignKey, TableInfo, TableKind};

/// A column as [`crate::ports::Database::columns`] gives it, with its table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TableColumn {
    pub table: String,
    pub name: String,
    pub column_type: String,
    pub nullable: bool,
    /// (Part of) the primary key.
    pub primary: bool,
    pub comment: String,
}

#[derive(Clone, Debug, Default)]
pub struct SchemaTable {
    pub name: String,
    pub kind: TableKind,
    /// An estimate.
    pub rows: Option<u64>,
    pub comment: String,
    /// In the order of the table.
    pub columns: Vec<TableColumn>,
}

/// All tables of a database with their columns, and the foreign keys they
/// declare.
#[derive(Clone, Debug, Default)]
pub struct Schema {
    pub tables: Vec<SchemaTable>,
    pub foreign_keys: Vec<ForeignKey>,
    /// Where each table is, by its name in lower case.
    by_name: HashMap<String, Vec<usize>>,
    bin: Option<Bin>,
}

impl Drop for Schema {
    fn drop(&mut self) {
        if let Some(bin) = self.bin.take() {
            let tables = std::mem::take(&mut self.tables);
            let keys = std::mem::take(&mut self.foreign_keys);
            bin.free((tables, keys, std::mem::take(&mut self.by_name)));
        }
    }
}

impl Schema {
    /// `columns` of one table have to be in its order; the tables can be mixed.
    pub fn new(
        tables: Vec<TableInfo>,
        columns: Vec<TableColumn>,
        foreign_keys: Vec<ForeignKey>,
    ) -> Self {
        let mut of_table: HashMap<String, Vec<TableColumn>> = HashMap::new();
        for column in columns {
            match of_table.get_mut(&column.table) {
                Some(list) => list.push(column),
                None => {
                    of_table.insert(column.table.clone(), vec![column]);
                }
            }
        }
        let tables: Vec<SchemaTable> = tables
            .into_iter()
            .map(|t| SchemaTable {
                columns: of_table.remove(&t.name).unwrap_or_default(),
                name: t.name,
                kind: t.kind,
                rows: t.rows_estimate,
                comment: t.comment,
            })
            .collect();
        let mut by_name: HashMap<String, Vec<usize>> = HashMap::new();
        for (i, t) in tables.iter().enumerate() {
            by_name.entry(t.name.to_lowercase()).or_default().push(i);
        }
        Self {
            tables,
            foreign_keys,
            by_name,
            bin: None,
        }
    }

    /// Has the names freed through `bin` when they go.
    pub fn free_on(&mut self, bin: &Bin) {
        self.bin = Some(bin.clone());
    }

    /// The table with this name, or else one that differs only in case.
    pub fn table(&self, name: &str) -> Option<&SchemaTable> {
        let found = self.by_name.get(&name.to_lowercase())?;
        let mut tables = found.iter().map(|i| &self.tables[*i]);
        tables
            .clone()
            .find(|t| t.name == name)
            .or_else(|| tables.next())
    }
}
