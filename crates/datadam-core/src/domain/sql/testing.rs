//! Shared by the tests.

use std::ops::Range;

use super::Dialect;

// The MySQL tests from before there were dialects call these.
pub(super) fn split_statements(text: &str) -> Vec<Range<usize>> {
    super::split_statements(Dialect::MySql, text)
}

/// Waits for `read` for so long that only a slow computer needs it, unless
/// each statement or parenthesis looks through all that follow it: then it
/// is minutes.
pub(super) fn ends_in_time(what: &str, read: impl FnOnce() -> bool + Send + 'static) -> bool {
    let (done, wait) = std::sync::mpsc::channel();
    std::thread::spawn(move || done.send(read()));
    let limit = std::time::Duration::from_secs(20);
    wait.recv_timeout(limit)
        .unwrap_or_else(|e| panic!("{what}: {e}"))
}

pub(super) mod postgres {
    use crate::domain::sql::{Dialect::Postgres, split_statements};

    pub(in crate::domain::sql) fn statements(sql: &str) -> Vec<&str> {
        split_statements(Postgres, sql)
            .into_iter()
            .map(|r| &sql[r])
            .collect()
    }
}
