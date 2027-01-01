//! Use cases: what a user can do, as plain functions and small state
//! machines over domain types. The iced app calls these and only turns the
//! outcome into UI state; every rule here has its own unit tests.

pub mod complete;
pub mod export_all;
pub mod fk_cache;
pub mod paging;
pub mod passwords;
pub mod row_graph;
pub mod rows;
pub mod run;
pub mod saved_queries;
pub mod schema_cache;
pub mod stop;
pub mod transaction;
pub mod update;
