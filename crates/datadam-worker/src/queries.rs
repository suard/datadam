//! The saved queries: reading and changing their file, and whether SQL may be
//! saved.

use std::fmt;
use std::sync::Arc;

use datadam_core::domain::{Dialect, NotSavable, QueryChange, QueryChanged, SavedQuery};
use datadam_core::error::QueryError;
use datadam_core::ports::QueryStore;
use datadam_core::usecase::saved_queries::may_save;

use crate::{PANICKED, jobs};

/// Why a query was not changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChangeFailed {
    NotSavable(NotSavable),
    Store(QueryError),
}

impl fmt::Display for ChangeFailed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ChangeFailed::NotSavable(e) => e.fmt(f),
            ChangeFailed::Store(e) => e.fmt(f),
        }
    }
}

#[derive(Clone)]
pub(crate) struct Queries {
    store: Arc<dyn QueryStore>,
    /// Held during a change: one at a time, in the order they were asked for.
    turn: Arc<tokio::sync::Mutex<()>>,
}

impl Queries {
    pub(crate) fn new(store: Arc<dyn QueryStore>) -> Self {
        Self {
            store,
            turn: Arc::default(),
        }
    }

    pub(crate) async fn list(self) -> Result<Arc<Vec<SavedQuery>>, String> {
        let read = tokio::task::spawn_blocking(move || self.store.list());
        let read = read.await.unwrap_or_else(|_| Err(PANICKED.into()));
        read.map(Arc::new)
    }

    /// Quitting waits until it is on the disk: the lock goes along with the work.
    pub(crate) async fn change(
        self,
        change: QueryChange,
        mut dialects: Vec<Dialect>,
    ) -> Result<QueryChanged, ChangeFailed> {
        let turn = self.turn.lock_owned().await;
        // Nothing is saved that the dialect of its own connection was not asked about.
        if let QueryChange::Add { home, .. }
        | QueryChange::Update {
            home: Some(home), ..
        } = &change
        {
            dialects.push(home.driver.dialect());
        }
        let store = self.store;
        let changed = tokio::task::spawn_blocking(move || {
            let _turn = turn;
            if let Some(sql) = change.sql() {
                may_save(sql, &dialects).map_err(ChangeFailed::NotSavable)?;
            }
            store.change(change).map_err(ChangeFailed::Store)
        });
        let panicked = || ChangeFailed::Store(QueryError::Failed(PANICKED.into()));
        changed.await.unwrap_or_else(|_| Err(panicked()))
    }
}

pub(crate) async fn check(sql: Arc<String>, dialects: Vec<Dialect>) -> Result<(), NotSavable> {
    let checked = jobs::run("check", move |_| may_save(&sql, &dialects)).await;
    // What could not be read is not known to only read.
    checked.unwrap_or_else(|statement| Err(NotSavable::Writes { statement }))
}
