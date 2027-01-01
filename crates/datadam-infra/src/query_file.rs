//! The saved queries as JSON in the OS config directory.

use std::path::PathBuf;

use datadam_core::domain::{QueryChange, QueryChanged, SavedQuery};
use datadam_core::error::QueryError;
use datadam_core::ports::QueryStore;

use crate::private_file;

const NOT_YET: &str = "Queries can't be saved yet";

/// The saved queries as a JSON file.
pub struct FileQueryStore {
    #[expect(dead_code, reason = "the file comes in the next commit")]
    path: Option<PathBuf>,
}

impl FileQueryStore {
    /// `queries.json` in the OS config directory.
    pub fn system() -> Self {
        Self::at(private_file::in_config_dir("queries.json"))
    }

    /// A store at `path`; with `None` nothing can be saved.
    pub fn at(path: Option<PathBuf>) -> Self {
        Self { path }
    }
}

impl QueryStore for FileQueryStore {
    fn list(&self) -> Result<Vec<SavedQuery>, String> {
        Err(NOT_YET.into())
    }

    fn change(&self, _: QueryChange) -> Result<QueryChanged, QueryError> {
        Err(QueryError::Failed(NOT_YET.into()))
    }
}
