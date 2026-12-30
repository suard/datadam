//! Datadam — a lightweight database tool in Rust, inspired by DBeaver.

pub mod app;
pub mod platform;
pub mod ui;

pub use datadam_worker as worker;
pub use datadam_worker::version;
