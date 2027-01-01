//! SQL: writing it, running it, and answers that come late.
//!
//! One program for many files: cargo runs their tests side by side, and links
//! the app only once. What needs a process of its own is a file in `tests/`.

#[path = "../window/mod.rs"]
mod window;

mod analysis_app;
mod caret_popup;
mod clause_app;
mod completion_app;
mod dialect_app;
mod escape_app;
mod held_keys_app;
mod history_app;
mod keyboard_app;
mod late_answers_app;
mod late_rows_app;
mod late_runs_app;
mod postgres_guard_app;
mod query_error_app;
mod run_guard_app;
mod saved_queries_app;
mod saved_query_closing_app;
mod saved_query_walk_app;
mod transaction_app;
mod undo_app;
