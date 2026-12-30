//! Running SQL under a connection's mode.

use crate::domain::sql;
use crate::domain::{ConnectionMode, Dialect, OffUi, Script, StatementFacts};

/// What to do with SQL the user asked to run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RunDecision {
    /// Send it to the server.
    Run,
    /// Read-only connection and the SQL writes: nothing is sent. `statement`
    /// is the first statement that may change data.
    Refuse { statement: String },
    /// Ask first. On a cautious connection `writes` are all statements that
    /// may change data; on a normal one only the `unbounded` ones. `unbounded`
    /// are the `UPDATE` and `DELETE` statements without a `WHERE`, which change
    /// every row of their table (on any connection that allows writes).
    Confirm {
        writes: Vec<String>,
        unbounded: Vec<String>,
    },
}

/// What [`decide_run`] says in each mode: the mode can change between reading a
/// script and running it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Decisions {
    read_only: RunDecision,
    normal: RunDecision,
    cautious: RunDecision,
}

impl Decisions {
    pub fn new(script: &Script, off: &OffUi) -> Self {
        let decide = |mode| decide_run(script, mode, off);
        Self {
            read_only: decide(ConnectionMode::ReadOnly),
            normal: decide(ConnectionMode::Normal),
            cautious: decide(ConnectionMode::Cautious),
        }
    }

    pub fn asks_in(&self, mode: ConnectionMode) -> bool {
        let decision = match mode {
            ConnectionMode::ReadOnly => &self.read_only,
            ConnectionMode::Normal => &self.normal,
            ConnectionMode::Cautious => &self.cautious,
        };
        matches!(decision, RunDecision::Confirm { .. })
    }

    pub fn into_mode(self, mode: ConnectionMode) -> RunDecision {
        match mode {
            ConnectionMode::ReadOnly => self.read_only,
            ConnectionMode::Normal => self.normal,
            ConnectionMode::Cautious => self.cautious,
        }
    }
}

/// Decides whether a script may run on a connection in `mode`. The answer holds
/// the text of statements, so it is worked out where the script is read.
pub fn decide_run(script: &Script, mode: ConnectionMode, _: &OffUi) -> RunDecision {
    let texts = |which: fn(&StatementFacts) -> bool| -> Vec<String> {
        let facts = script.statements().iter().filter(|s| which(s));
        facts.map(|s| script.statement(s).to_string()).collect()
    };
    let Some(first) = script.statements().iter().find(|s| s.is_write) else {
        return RunDecision::Run;
    };
    match mode {
        ConnectionMode::ReadOnly => RunDecision::Refuse {
            statement: script.statement(first).to_string(),
        },
        ConnectionMode::Cautious => RunDecision::Confirm {
            writes: texts(|s| s.is_write),
            unbounded: texts(|s| s.is_unbounded_write),
        },
        ConnectionMode::Normal => {
            let unbounded = texts(|s| s.is_unbounded_write);
            if unbounded.is_empty() {
                return RunDecision::Run;
            }
            RunDecision::Confirm {
                writes: unbounded.clone(),
                unbounded,
            }
        }
    }
}

/// The data viewer pastes the filter and order into its `SELECT`. Refuse
/// anything that turns it into more than one statement (`1; DROP TABLE t`)
/// or, on a read-only connection, into a write (`1 INTO OUTFILE ...`).
pub fn check_table_select(
    dialect: Dialect,
    select: &str,
    mode: ConnectionMode,
) -> Result<(), String> {
    if sql::split_statements(dialect, select).len() != 1 {
        return Err(
            "The filter or order may not contain a ';' that starts another statement".into(),
        );
    }
    if !mode.allows_writes() && sql::is_write(dialect, select) {
        return Err("Connection is read-only: the filter or order would write".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{script, with_off_ui};

    // The MySQL tests from before there were dialects call these.
    fn decide_run(mode: ConnectionMode, sql: &str) -> RunDecision {
        let script = script(Dialect::MySql, sql);
        with_off_ui(|off| super::decide_run(&script, mode, off))
    }

    fn check_table_select(select: &str, mode: ConnectionMode) -> Result<(), String> {
        super::check_table_select(Dialect::MySql, select, mode)
    }

    const READ: &str = "SELECT * FROM t";
    const WRITE: &str = "SELECT 1; DELETE FROM t WHERE id = 1";

    #[test]
    fn reads_run_in_every_mode() {
        for mode in ConnectionMode::ALL {
            assert_eq!(decide_run(mode, READ), RunDecision::Run, "{mode:?}");
        }
    }

    #[test]
    fn writes_run_on_a_normal_connection() {
        assert_eq!(decide_run(ConnectionMode::Normal, WRITE), RunDecision::Run);
    }

    #[test]
    fn read_only_refuses_the_whole_run() {
        assert_eq!(
            decide_run(ConnectionMode::ReadOnly, WRITE),
            RunDecision::Refuse {
                statement: "DELETE FROM t WHERE id = 1".into()
            }
        );
    }

    #[test]
    fn cautious_asks_with_the_writing_statements() {
        assert_eq!(
            decide_run(ConnectionMode::Cautious, WRITE),
            RunDecision::Confirm {
                writes: vec!["DELETE FROM t WHERE id = 1".into()],
                unbounded: vec![],
            }
        );
    }

    #[test]
    fn normal_asks_before_a_write_without_where() {
        assert_eq!(
            decide_run(
                ConnectionMode::Normal,
                "UPDATE t SET a = 1 WHERE id = 1; DELETE FROM t"
            ),
            RunDecision::Confirm {
                writes: vec!["DELETE FROM t".into()],
                unbounded: vec!["DELETE FROM t".into()],
            }
        );
    }

    #[test]
    fn normal_runs_writes_with_where() {
        assert_eq!(decide_run(ConnectionMode::Normal, WRITE), RunDecision::Run);
    }

    #[test]
    fn cautious_asks_once_and_names_the_unbounded() {
        assert_eq!(
            decide_run(
                ConnectionMode::Cautious,
                "UPDATE t SET a = 1 WHERE id = 1; DELETE FROM t"
            ),
            RunDecision::Confirm {
                writes: vec![
                    "UPDATE t SET a = 1 WHERE id = 1".into(),
                    "DELETE FROM t".into()
                ],
                unbounded: vec!["DELETE FROM t".into()],
            }
        );
    }

    #[test]
    fn read_only_still_refuses() {
        assert_eq!(
            decide_run(ConnectionMode::ReadOnly, "DELETE FROM t"),
            RunDecision::Refuse {
                statement: "DELETE FROM t".into()
            }
        );
    }

    #[test]
    fn the_decisions_are_those_of_each_mode() {
        for sql in ["SELECT 1", WRITE, "DELETE FROM t"] {
            let script = script(Dialect::MySql, sql);
            let decisions = with_off_ui(|off| Decisions::new(&script, off));
            for mode in ConnectionMode::ALL {
                let decision = decide_run(mode, sql);
                let asks = matches!(decision, RunDecision::Confirm { .. });
                assert_eq!(decisions.asks_in(mode), asks, "{mode:?}: {sql}");
                assert_eq!(decisions.clone().into_mode(mode), decision);
            }
        }
    }

    #[test]
    fn table_select_is_one_statement() {
        let select = "SELECT * FROM t WHERE 1; DROP TABLE t";
        assert!(check_table_select(select, ConnectionMode::Normal).is_err());
        assert!(check_table_select("SELECT * FROM t", ConnectionMode::Normal).is_ok());
    }

    #[test]
    fn table_select_on_read_only_does_not_write() {
        let select = "SELECT * FROM t INTO OUTFILE '/tmp/x'";
        assert!(check_table_select(select, ConnectionMode::Normal).is_ok());
        assert!(check_table_select(select, ConnectionMode::ReadOnly).is_err());
    }
}

#[cfg(test)]
mod postgres_tests {
    use super::*;
    use crate::testing::{script, with_off_ui};

    const CTE: &str = "WITH d AS (DELETE FROM t RETURNING *) SELECT * FROM d";

    #[test]
    fn a_cte_that_deletes_every_row_is_guarded_in_every_mode() {
        let script = script(Dialect::Postgres, CTE);
        let decide = |mode| with_off_ui(|off| decide_run(&script, mode, off));
        let confirm = RunDecision::Confirm {
            writes: vec![CTE.into()],
            unbounded: vec![CTE.into()],
        };
        assert_eq!(decide(ConnectionMode::Normal), confirm);
        assert_eq!(decide(ConnectionMode::Cautious), confirm);
        assert_eq!(
            decide(ConnectionMode::ReadOnly),
            RunDecision::Refuse {
                statement: CTE.into()
            }
        );
    }

    #[test]
    fn a_table_filter_cannot_start_another_statement() {
        let check = |filter: &str, mode| {
            let select = format!("SELECT * FROM t WHERE {filter} LIMIT 10");
            check_table_select(Dialect::Postgres, &select, mode)
        };
        let normal = ConnectionMode::Normal;
        assert!(check("true; DROP TABLE t", normal).is_err());
        assert!(check("true); DROP TABLE t; (", normal).is_err());
        assert!(check(r"a = 'x\'; DROP TABLE t; --'", normal).is_err());
        assert!(check("a = $$;$$", normal).is_ok());
        let read_only = ConnectionMode::ReadOnly;
        assert!(check("a = $$;$$", read_only).is_ok());
        assert!(check("nextval('s') > 0", read_only).is_err());
    }
}
