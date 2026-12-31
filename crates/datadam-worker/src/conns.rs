//! The open connections. A connect can take long, and the app can have given it up
//! or have started another one when it ends: each has a number, and one that is
//! over never gets, replaces or closes the place of a newer one.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use datadam_core::domain::ConnId;
use datadam_core::ports::Database;

#[derive(Clone, Default)]
pub(crate) struct Conns(Arc<Mutex<HashMap<ConnId, Known>>>);

/// What is known of a connection.
#[derive(Default)]
struct Known {
    /// The attempts up to this one are over.
    over: u64,
    open: Option<Open>,
}

#[derive(Clone)]
pub(crate) struct Open {
    pub attempt: u64,
    pub db: Arc<dyn Database>,
}

impl Conns {
    pub(crate) fn open(&self, id: ConnId) -> Option<Open> {
        self.0.lock().unwrap().get(&id)?.open.clone()
    }

    /// The database of a connection, or why there is none.
    pub(crate) fn get(&self, id: ConnId) -> Result<Arc<dyn Database>, String> {
        let open = self.open(id);
        open.map(|o| o.db).ok_or_else(|| "Not connected".into())
    }

    pub(crate) fn is_over(&self, id: ConnId, attempt: u64) -> bool {
        let known = self.0.lock().unwrap();
        known.get(&id).is_some_and(|k| attempt <= k.over)
    }

    /// Ends the attempts up to this one. Gives the connection that one of them made,
    /// for the caller to close: from now on nothing starts on it.
    #[must_use]
    pub(crate) fn end(&self, id: ConnId, up_to: u64) -> Option<Arc<dyn Database>> {
        let mut known = self.0.lock().unwrap();
        let known = known.entry(id).or_default();
        known.over = known.over.max(up_to);
        let ended = known.open.take_if(|o| o.attempt <= up_to);
        ended.map(|o| o.db)
    }

    /// Keeps what an attempt opened, unless that is over by now. Then the caller
    /// has to close it.
    #[must_use]
    pub(crate) fn keep(&self, id: ConnId, attempt: u64, db: &Arc<dyn Database>) -> bool {
        let mut known = self.0.lock().unwrap();
        let known = known.entry(id).or_default();
        if attempt <= known.over {
            return false;
        }
        known.open = Some(Open {
            attempt,
            db: db.clone(),
        });
        true
    }
}
