//! Datadam's core: the domain types and rules, the use cases built on them,
//! and the ports (traits) through which they reach the outside world.
//!
//! This crate knows nothing of iced, MySQL, the keychain or the file system;
//! its dependencies keep it that way. Adapters in other crates implement the
//! ports, and the app wires them together.

pub mod domain;
pub mod error;
pub mod ports;
#[cfg(any(test, feature = "test-support"))]
pub mod testing;
pub mod usecase;
