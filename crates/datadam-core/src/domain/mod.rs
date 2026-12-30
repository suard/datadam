//! The domain: plain data and pure rules. Nothing in here talks to the outside
//! world (no UI, no database driver, no keychain, no file system).

pub mod connection;
pub mod dialect;
pub mod edit;
mod escape;
pub mod export;
pub mod fk;
pub mod model;
pub mod relations;
pub mod sql;
pub mod update;

pub use connection::*;
pub use dialect::Dialect;
pub use edit::{EditValue, RowEdit, RowKey};
pub use model::*;
pub use relations::*;
pub use update::{Blocked, InvalidVersion, Progress, Release, Settings, Version};
