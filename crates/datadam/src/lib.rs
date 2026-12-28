//! Datadam — a lightweight database tool in Rust, inspired by DBeaver.

pub mod app;
pub mod platform;
pub mod ui;
pub mod worker;

use datadam_core::domain::Version;

/// The version of this program.
pub fn version() -> Version {
    env!("CARGO_PKG_VERSION")
        .parse()
        .expect("the workspace version is major.minor.patch")
}
