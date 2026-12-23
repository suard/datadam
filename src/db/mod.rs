//! Database adapters. The app only talks to the [`crate::ports::Database`]
//! port; every driver (MySQL and MariaDB for now, later e.g. PostgreSQL or
//! SQLite) implements it. The data it returns lives in [`crate::domain`].

pub mod mysql;

pub use crate::domain::edit::{EditValue, RowEdit, RowKey};
pub use crate::domain::model::*;
