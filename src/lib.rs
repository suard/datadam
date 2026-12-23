//! Datadam — a lightweight database tool in Rust, inspired by DBeaver.

pub mod app;
pub mod config;
pub mod db;
pub mod domain;
pub mod platform;
pub mod ports;
pub mod secrets;
pub mod testing;
pub mod ui;
pub mod usecase;
pub mod worker;

// Kept at their old paths while the rest of the app moves over.
pub use domain::{export, fk, sql};
