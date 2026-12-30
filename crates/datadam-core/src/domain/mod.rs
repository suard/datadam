//! The domain: plain data and pure rules. Nothing in here talks to the outside
//! world (no UI, no database driver, no keychain, no file system).

mod bin;
pub mod connection;
pub mod dialect;
pub mod edit;
mod escape;
pub mod export;
pub mod failure;
pub mod fk;
pub mod model;
pub mod relations;
mod reserved;
mod rows;
pub mod schema;
mod script;
pub mod sql;
pub mod update;

pub use bin::Bin;
pub use connection::*;
pub use dialect::Dialect;
pub use edit::{EditValue, RowEdit, RowKey};
pub use failure::ServerError;
pub use model::*;
pub use relations::*;
pub use rows::{OffUi, Rows, Sort, off_ui};
pub use schema::{Schema, SchemaTable, TableColumn};
pub use script::Script;
pub(crate) use script::StatementFacts;
pub use update::{Blocked, InvalidVersion, Progress, Release, Settings, Version};
