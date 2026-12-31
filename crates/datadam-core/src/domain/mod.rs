//! The domain: plain data and pure rules. Nothing in here talks to the outside
//! world (no UI, no database driver, no keychain, no file system).

pub mod calls;
pub mod connection;
pub mod database_url;
pub mod dialect;
pub mod edit;
mod escape;
pub mod export;
pub mod failure;
pub mod fk;
pub mod limit;
pub mod model;
pub mod relations;
mod reserved;
pub mod schema;
pub mod settings;
pub mod sql;
pub mod update;

pub use connection::*;
pub use dialect::Dialect;
pub use edit::{EditValue, RowEdit, RowKey};
pub use failure::ServerError;
pub use model::*;
pub use relations::*;
pub use schema::{Schema, SchemaTable, TableColumn};
pub use settings::{FoundSettings, Settings, SettingsProblem, ThemeChoice, ViewSettings};
pub use update::{Blocked, InvalidVersion, Progress, Release, UpdateSettings, Version};
