//! Running SQL under a connection's mode.

use crate::domain::sql;
use crate::domain::{ConnectionMode, Dialect};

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

/// Decides whether SQL may run on a connection in `mode`.
pub fn decide_run(dialect: Dialect, mode: ConnectionMode, script: &str) -> RunDecision {
    let writes: Vec<String> = sql::write_statements(dialect, script)
        .into_iter()
        .map(str::to_string)
        .collect();
    if writes.is_empty() {
        return RunDecision::Run;
    }
    let unbounded: Vec<String> = sql::unbounded_writes(dialect, script)
        .into_iter()
        .map(str::to_string)
        .collect();
    match mode {
        ConnectionMode::ReadOnly => RunDecision::Refuse {
            statement: writes.into_iter().next().expect("not empty"),
        },
        ConnectionMode::Cautious => RunDecision::Confirm { writes, unbounded },
        ConnectionMode::Normal if !unbounded.is_empty() => RunDecision::Confirm {
            writes: unbounded.clone(),
            unbounded,
        },
        ConnectionMode::Normal => RunDecision::Run,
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

    // The MySQL tests from before there were dialects call these.
    fn decide_run(mode: ConnectionMode, script: &str) -> RunDecision {
        super::decide_run(Dialect::MySql, mode, script)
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

    const CTE: &str = "WITH d AS (DELETE FROM t RETURNING *) SELECT * FROM d";

    #[test]
    fn a_cte_that_deletes_every_row_is_guarded_in_every_mode() {
        let decide = |mode| decide_run(Dialect::Postgres, mode, CTE);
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
