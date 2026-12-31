//! How many rows of a query to ask for: the first ones at once, and more when
//! the user gets near their end. For that the query runs again.

use std::borrow::Borrow;
use std::sync::Arc;

use crate::domain::{DriverKind, OffUi, ResultSet, Rows, Script};
use crate::error::OnlyOnce;

/// The rows of a query to begin with. Scrolling gets more.
pub const FIRST_ROWS: usize = 1_000;
/// Each time this many times as many.
const MORE_TIMES: usize = 10;
/// What is kept of a result that can't be asked for again.
const ONLY_ONCE_ROWS: usize = 100_000;
/// More than this the screen can't take.
pub const MAX_ROWS: usize = 1_000_000;

/// What was run, to ask for more of its rows.
#[derive(Debug, Clone)]
pub struct Ran {
    pub sql: Arc<Script>,
    pub database: Option<String>,
    /// How many rows were asked for.
    pub rows: usize,
    /// Asking again does nothing else.
    again: bool,
    /// Why it can't run again after all, once that turned out.
    refused: Option<OnlyOnce>,
    /// Scrolling does not ask for more: that failed.
    stopped: bool,
    /// The rows of a table were asked for up to this limit, which `sql` lacks.
    limit: Option<usize>,
}

impl Ran {
    pub fn new(server: DriverKind, script: &Arc<Script>, database: Option<String>) -> Self {
        let again = script.can_read_again(server);
        let single = script.statements().len() == 1;
        Self {
            sql: script.clone(),
            database,
            rows: if again || !single {
                FIRST_ROWS
            } else {
                ONLY_ONCE_ROWS
            },
            again,
            refused: None,
            stopped: false,
            limit: None,
        }
    }

    /// The rows of a table, from a `select` that was read with
    /// [`Script::of_table`]. Asking again is for all rows, so without the `limit`.
    /// When the script does not know that query, it can't be asked again.
    pub fn of_table(server: DriverKind, select: &Arc<Script>, limit: usize) -> Self {
        let all = select.all_rows();
        let mut ran = Self::new(server, all.unwrap_or(select), None);
        ran.again &= all.is_some();
        ran.limit = Some(limit);
        ran
    }

    /// Whether asking it again would do nothing else than give rows.
    pub fn can_repeat(&self) -> bool {
        self.again && self.refused.is_none()
    }

    /// Why it can't run again after all.
    pub fn refused(&self) -> Option<&OnlyOnce> {
        self.refused.as_ref()
    }

    /// Which server it was is only sure once there was an answer.
    pub fn confirm(&mut self, server: DriverKind) {
        self.again &= self.sql.can_read_again(server);
    }

    /// With more rows, unless that would be too many to show. Of a table there
    /// are as many as the user asked for.
    pub fn more(&self) -> Option<Self> {
        (self.can_repeat() && self.limit.is_none() && !self.stopped && self.rows < MAX_ROWS).then(
            || Self {
                rows: (self.rows * MORE_TIMES).min(MAX_ROWS),
                ..self.clone()
            },
        )
    }

    /// Whether `results`, which it gave, lack rows that it can be asked for.
    pub fn has_unread(&self, results: &[impl Borrow<ResultSet>]) -> bool {
        self.can_repeat() && matches!(results, [set] if self.lacks_rows(set.borrow()))
    }

    /// Whether there are more rows than those in `set`, or can be: a table that
    /// gave as many as the limit may have had no others.
    pub fn lacks_rows(&self, set: &ResultSet) -> bool {
        set.truncated || self.limit.is_some_and(|limit| set.rows.len() >= limit)
    }

    /// It never runs again.
    pub fn refuse(&mut self, why: OnlyOnce) {
        self.refused = Some(why);
    }

    /// Asking for more failed: scrolling does not do so again and again. Who
    /// asks for all rows can still try.
    pub fn stop_growing(&mut self) {
        self.stopped = true;
    }
}

/// Whether the rows in `old` are still the first ones in `new`, which came when
/// the query ran again. Without an `ORDER BY` they can change place.
pub fn goes_on(old: &Rows, new: &[impl Borrow<ResultSet>], off: &OffUi) -> bool {
    match new {
        [new] => {
            let new = &new.borrow().rows;
            old.len() <= new.len() && old.iter(off).zip(new.iter(off)).all(|(a, b)| a == b)
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{Cell, Dialect};
    use crate::testing::{script, table_script, with_off_ui};

    fn asked(server: DriverKind, sql: &str) -> Ran {
        Ran::new(server, &script(server.dialect(), sql), None)
    }

    fn ran(sql: &str) -> Ran {
        asked(DriverKind::MySql, sql)
    }

    fn set(rows: &[&str], truncated: bool) -> ResultSet {
        ResultSet {
            rows: rows
                .iter()
                .map(|r| vec![Cell::Text((*r).into())])
                .collect::<Vec<_>>()
                .into(),
            truncated,
            ..ResultSet::default()
        }
    }

    #[test]
    fn only_a_single_query_is_asked_again() {
        assert!(ran("SELECT * FROM t LIMIT 100000").more().is_some());
        for sql in [
            "SELECT 1; SELECT 2",
            "DELETE FROM t RETURNING *",
            "CALL p()",
        ] {
            assert!(ran(sql).more().is_none(), "{sql}");
        }
        assert_eq!(ran("CALL p()").rows, ONLY_ONCE_ROWS);
        // Not past what the screen can take.
        let last = std::iter::successors(Some(ran("SELECT 1")), Ran::more).last();
        assert_eq!(last.unwrap().rows, MAX_ROWS);
    }

    #[test]
    fn a_function_that_can_do_anything_runs_once() {
        for server in DriverKind::ALL {
            for sql in [
                "SELECT nextval('s')",
                "SELECT NEXTVAL(s) FROM t",
                "SELECT schrijf(id) FROM t",
            ] {
                let ran = asked(server, sql);
                assert!(!ran.can_repeat() && ran.more().is_none(), "{sql}");
                assert_eq!(ran.rows, ONLY_ONCE_ROWS, "{sql}");
            }
            let mut ran = asked(server, "SELECT nvl(a, 1) FROM t");
            // The saved settings can name the wrong server.
            ran.confirm(DriverKind::MySql);
            assert!(!ran.can_repeat(), "{server:?}");
            let mut ran = asked(server, "SELECT upper(a), count(*) FROM t");
            ran.confirm(DriverKind::MariaDb);
            assert!(ran.can_repeat() && ran.more().is_some(), "{server:?}");
        }
    }

    #[test]
    fn the_dialect_decides_what_only_reads() {
        // A comment for PostgreSQL only.
        let sql = "SELECT 1 --a FOR UPDATE";
        assert!(asked(DriverKind::MySql, sql).more().is_none());
        assert!(asked(DriverKind::Postgres, sql).more().is_some());
    }

    #[test]
    fn rows_are_unread_when_a_single_result_was_cut() {
        let (cut, whole) = (set(&["1"], true), set(&["1"], false));
        let mut query = ran("SELECT 1");
        assert!(query.has_unread(std::slice::from_ref(&cut)));
        assert!(!query.has_unread(&[whole]) && !query.has_unread(&[] as &[ResultSet]));
        assert!(!query.has_unread(&[cut.clone(), cut.clone()]));
        assert!(!ran("CALL p()").has_unread(std::slice::from_ref(&cut)));
        query.stop_growing();
        assert!(query.has_unread(std::slice::from_ref(&cut)) && query.more().is_none());
        query.refuse(OnlyOnce::ChangesSomething);
        assert!(!query.has_unread(&[cut]) && !query.can_repeat());
    }

    #[test]
    fn a_table_is_asked_again_without_its_limit() {
        let of = |select| table_script(Dialect::MySql, select, 2);
        let table = |select| Ran::of_table(DriverKind::MySql, &of(select), 2);
        let ran = table("SELECT * FROM t WHERE a = 1 ORDER BY b LIMIT 2");
        assert_eq!(ran.sql.text(), "SELECT * FROM t WHERE a = 1 ORDER BY b");
        assert!(ran.has_unread(&[set(&["1", "2"], false)]));
        assert!(!ran.has_unread(&[set(&["1"], false)]), "that is all");
        assert!(ran.more().is_none(), "scrolling keeps to the limit");
        let writes = table("SELECT * FROM t WHERE schrijf(a) LIMIT 2");
        assert!(!writes.has_unread(&[set(&["1", "2"], false)]));
    }

    /// After a comment the limit is on the next line.
    #[test]
    fn the_limit_of_a_table_can_be_on_its_own_line() {
        for server in DriverKind::ALL {
            let of = |filter: &str, order_by: &str| {
                let select = server.dialect().select_table("s", "t", filter, order_by, 2);
                Ran::of_table(server, &table_script(server.dialect(), &select, 2), 2)
            };
            let full = [set(&["1", "2"], false)];
            for (filter, order_by, end) in [
                ("a = 1", "", "WHERE a = 1"),
                ("a = 1 -- deel", "", "WHERE a = 1 -- deel"),
                ("", "b -- LIMIT 2", "ORDER BY b -- LIMIT 2"),
            ] {
                let ran = of(filter, order_by);
                let sql = ran.sql.text();
                assert!(sql.ends_with(end), "{sql}");
                assert!(ran.has_unread(&full), "{sql}");
            }
        }
    }

    #[test]
    fn a_table_query_that_is_not_recognised_can_have_more_rows() {
        for select in ["SELECT * FROM t LIMIT 3", "SELECT * FROM t"] {
            let select_of_table = table_script(Dialect::MySql, select, 2);
            let ran = Ran::of_table(DriverKind::MySql, &select_of_table, 2);
            let full = set(&["1", "2"], false);
            assert!(ran.lacks_rows(&full) && !ran.lacks_rows(&set(&["1"], false)));
            assert!(!ran.can_repeat() && !ran.has_unread(&[full]), "{select}");
        }
    }

    #[test]
    fn notices_rows_that_changed_place() {
        let same_start = |old: &Rows, new: &[ResultSet]| with_off_ui(|off| goes_on(old, new, off));
        let old = set(&["1", "2"], true).rows;
        assert!(same_start(&old, &[set(&["1", "2", "3"], false)]));
        assert!(!same_start(&old, &[set(&["2", "1", "3"], false)]));
        assert!(!same_start(&old, &[set(&["1"], false)]));
        assert!(!same_start(&old, &[] as &[ResultSet]));
    }
}
