//! SQL that was read once, with all that has to be known of it before and after
//! it runs.

use std::ops::Range;
use std::sync::Arc;

use super::sql::{self, TxEffect};
use super::{Dialect, DriverKind, OffUi};

/// SQL to run, and what each of its statements does. Reading it takes longer the
/// more text there is, so that is a job of the worker. What it found goes along
/// with the text: nobody has to read it again, and it is always about this text.
#[derive(Debug)]
pub struct Script {
    text: Arc<str>,
    dialect: Dialect,
    statements: Vec<StatementFacts>,
    transaction: TxSummary,
    changes_tables: bool,
    /// For each server: they know other functions, and which one it is can turn
    /// out later.
    can_read_again: [bool; DriverKind::ALL.len()],
    may_change_database: bool,
    cannot_commit: bool,
    /// Without and with an open transaction.
    may_have_committed: [[bool; 2]; DriverKind::ALL.len()],
    /// Whether none of the statements does more than read, on each server.
    only_reads: [bool; DriverKind::ALL.len()],
    /// The same query without its limit, when it is one for the rows of a table.
    all_rows: Option<Arc<Script>>,
}

/// What all the statements together do to a transaction. The app asks that of
/// a script of any length, so it is summed up here and not when asked.
#[derive(Debug)]
pub(crate) struct TxSummary {
    /// The first statement that matters changes data, so a tab that commits by
    /// hand starts a transaction before it.
    pub begins: bool,
    /// How many statements change data.
    pub data_changes: usize,
    /// What the script does when it runs in full: `[0]` without a transaction
    /// open before it, `[1]` with one.
    followed: [Followed; 2],
    /// The first statement that commits implicitly.
    pub implicit_commit: Option<usize>,
    /// It has a `COMMIT` or `ROLLBACK`.
    pub ends_one: bool,
}

/// A transaction after a script that ran in full.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Followed {
    pub open: bool,
    /// One was started or ended, so what was counted before is gone.
    pub restarted: bool,
    /// Statements that changed data in it, since `restarted`.
    pub statements: usize,
    /// The last statement that committed one that was open.
    pub committed_by: Option<usize>,
}

impl TxSummary {
    fn of(dialect: Dialect, statements: &[StatementFacts]) -> Self {
        let effect = |which: fn(TxEffect) -> bool| {
            statements.iter().position(|s| which(s.transaction_effect))
        };
        let first = statements.iter().find(|s| {
            s.needs_transaction
                || s.configures_transactions
                || s.changes_data
                || s.transaction_effect != TxEffect::None
        });
        Self {
            begins: first.is_some_and(|s| {
                s.needs_transaction
                    || !s.configures_transactions && s.transaction_effect == TxEffect::None
            }),
            data_changes: statements.iter().filter(|s| s.changes_data).count(),
            followed: [false, true].map(|open| Followed::of(dialect, statements, open)),
            implicit_commit: effect(|e| e == TxEffect::ImplicitCommit),
            ends_one: effect(|e| matches!(e, TxEffect::Commit | TxEffect::Rollback)).is_some(),
        }
    }

    pub fn followed(&self, was_open: bool) -> Followed {
        self.followed[usize::from(was_open)]
    }
}

impl Followed {
    /// Follows the script statement by statement.
    fn of(dialect: Dialect, statements: &[StatementFacts], was_open: bool) -> Self {
        let mut tx = Self {
            open: was_open,
            restarted: false,
            statements: 0,
            committed_by: None,
        };
        for (at, stmt) in statements.iter().enumerate() {
            match stmt.transaction_effect {
                // PostgreSQL only warns about a second BEGIN.
                TxEffect::Begin if tx.open && dialect == Dialect::Postgres => {}
                TxEffect::Begin => {
                    // Starting a transaction commits the one that is open.
                    if tx.open {
                        tx.committed_by = Some(at);
                    }
                    tx.restart(true);
                }
                TxEffect::Commit | TxEffect::Rollback => tx.restart(false),
                TxEffect::ImplicitCommit => {
                    if tx.open {
                        tx.committed_by = Some(at);
                    }
                    tx.restart(false);
                }
                // Refused inside a transaction, so none was open.
                TxEffect::Standalone => {}
                TxEffect::None => {
                    if tx.open && stmt.changes_data {
                        tx.statements += 1;
                    }
                }
            }
        }
        tx
    }

    fn restart(&mut self, open: bool) {
        self.open = open;
        self.restarted = true;
        self.statements = 0;
    }
}

/// What the functions of the same name in [`sql`] say about one statement.
#[derive(Debug)]
pub(crate) struct StatementFacts {
    range: Range<usize>,
    pub is_write: bool,
    /// An `UPDATE` or `DELETE` without a `WHERE`.
    pub is_unbounded_write: bool,
    pub changes_data: bool,
    pub changes_tables: bool,
    pub needs_transaction: bool,
    pub configures_transactions: bool,
    pub transaction_effect: TxEffect,
}

impl Script {
    pub fn analyse(dialect: Dialect, sql: &str, _: &OffUi) -> Self {
        let facts = |range: Range<usize>| {
            let statement = &sql[range.clone()];
            StatementFacts {
                range,
                is_write: sql::is_write(dialect, statement),
                is_unbounded_write: sql::is_unbounded_write(dialect, statement),
                changes_data: sql::changes_data(dialect, statement),
                changes_tables: sql::changes_tables(dialect, statement),
                needs_transaction: sql::needs_transaction(dialect, statement),
                configures_transactions: sql::configures_transactions(dialect, statement),
                transaction_effect: sql::transaction_effect(dialect, statement),
            }
        };
        let ranges = sql::split_statements(dialect, sql);
        let only_reads = DriverKind::ALL.map(|server| {
            let reads = |r: &Range<usize>| sql::can_read_again(server, &sql[r.clone()]);
            ranges.iter().all(reads)
        });
        let statements: Vec<_> = ranges.into_iter().map(facts).collect();
        Self {
            text: sql.into(),
            dialect,
            transaction: TxSummary::of(dialect, &statements),
            changes_tables: statements.iter().any(|s| s.changes_tables),
            statements,
            can_read_again: DriverKind::ALL.map(|server| sql::can_read_again(server, sql)),
            may_change_database: sql::may_change_database(sql),
            cannot_commit: sql::cannot_commit(dialect, sql),
            // Only asked for a server of this dialect; for another it is not known.
            may_have_committed: DriverKind::ALL.map(|server| {
                let other = server.dialect() != dialect;
                [false, true].map(|open| other || sql::may_have_committed(server, sql, open))
            }),
            only_reads,
            all_rows: None,
        }
    }

    /// Reads a `select` that a driver made for the rows of a table: it ends with
    /// the `limit`. When that is not how it ends, nobody can ask for all rows.
    pub fn of_table(dialect: Dialect, select: &str, limit: usize, off: &OffUi) -> Self {
        let all = select
            .strip_suffix(&format!("LIMIT {limit}"))
            // After a comment the limit is on the next line.
            .and_then(|all| all.strip_suffix([' ', '\n']));
        Self {
            all_rows: all.map(|all| Arc::new(Self::analyse(dialect, all, off))),
            ..Self::analyse(dialect, select, off)
        }
    }

    /// No SQL at all, for an error that is about none.
    pub fn empty(dialect: Dialect) -> Arc<Self> {
        Arc::new(Self {
            text: "".into(),
            dialect,
            statements: Vec::new(),
            transaction: TxSummary::of(dialect, &[]),
            changes_tables: false,
            can_read_again: [false; DriverKind::ALL.len()],
            may_change_database: false,
            cannot_commit: false,
            may_have_committed: [[false; 2]; DriverKind::ALL.len()],
            only_reads: [false; DriverKind::ALL.len()],
            all_rows: None,
        })
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    /// Whether there is nothing to run: no statements.
    pub fn is_empty(&self) -> bool {
        self.statements.is_empty()
    }

    /// Whether it may bring a MySQL or MariaDB session in another database: see
    /// [`sql::may_change_database`].
    pub fn may_change_database(&self) -> bool {
        self.may_change_database
    }

    /// Whether it can change which tables there are, or their columns.
    pub fn changes_tables(&self) -> bool {
        self.changes_tables
    }

    /// Whether it is one statement that never commits by itself: see
    /// [`sql::cannot_commit`].
    pub fn cannot_commit(&self) -> bool {
        self.cannot_commit
    }

    /// Whether it does nothing else than read, in all of its statements.
    pub fn only_reads(&self, server: DriverKind) -> bool {
        let mut all = DriverKind::ALL.iter().zip(self.only_reads);
        all.any(|(s, reads)| *s == server && reads)
    }

    /// See [`Self::of_table`].
    pub(crate) fn all_rows(&self) -> Option<&Arc<Self>> {
        self.all_rows.as_ref()
    }

    /// Whether it is one query that can simply be asked again.
    pub fn can_read_again(&self, server: DriverKind) -> bool {
        let mut all = DriverKind::ALL.iter().zip(self.can_read_again);
        all.any(|(s, again)| *s == server && again)
    }

    /// Whether something of it can be kept when it broke off, nobody knows where:
    /// see [`sql::may_have_committed`]. `open` says that it began in a transaction.
    pub fn may_have_committed(&self, server: DriverKind, open: bool) -> bool {
        let mut all = DriverKind::ALL.iter().zip(self.may_have_committed);
        all.any(|(s, kept)| *s == server && kept[usize::from(open)])
    }

    pub(crate) fn transaction(&self) -> &TxSummary {
        &self.transaction
    }

    pub(crate) fn dialect(&self) -> Dialect {
        self.dialect
    }

    pub(crate) fn statements(&self) -> &[StatementFacts] {
        &self.statements
    }

    /// The text of one of its [`Self::statements`].
    pub(crate) fn statement(&self, facts: &StatementFacts) -> &str {
        &self.text[facts.range.clone()]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{script, with_off_ui};

    #[test]
    fn it_says_what_each_statement_does() {
        // The names of what is true of a statement, and its effect.
        let facts = |dialect, sql| {
            let script = script(dialect, sql);
            let of = |s: &StatementFacts| {
                let names = [
                    (s.is_write, "write"),
                    (s.is_unbounded_write, "unbounded"),
                    (s.changes_data, "data"),
                    (s.changes_tables, "tables"),
                    (s.needs_transaction, "needs"),
                    (s.configures_transactions, "configures"),
                ];
                let names: Vec<_> = names.iter().filter(|n| n.0).map(|n| n.1).collect();
                let statement = script.statement(s).to_string();
                (statement, names.join(" "), s.transaction_effect)
            };
            script.statements().iter().map(of).collect::<Vec<_>>()
        };
        let sql = "SELECT 1; DELETE FROM t;\nCREATE TABLE u (a int); VACUUM; \
                   SET TRANSACTION READ ONLY; SET default_transaction_read_only = on; COMMIT";
        let expected = [
            ("SELECT 1", "", TxEffect::None),
            ("DELETE FROM t", "write unbounded data", TxEffect::None),
            (
                "CREATE TABLE u (a int)",
                "write data tables",
                TxEffect::None,
            ),
            ("VACUUM", "write", TxEffect::Standalone),
            ("SET TRANSACTION READ ONLY", "write needs", TxEffect::None),
            (
                "SET default_transaction_read_only = on",
                "write configures",
                TxEffect::None,
            ),
            ("COMMIT", "write", TxEffect::Commit),
        ];
        let expected = expected.map(|(sql, facts, effect)| (sql.into(), facts.into(), effect));
        assert_eq!(facts(Dialect::Postgres, sql), expected);
        let (_, facts, effect) = facts(Dialect::MySql, sql).swap_remove(2);
        assert_eq!(
            (facts.as_str(), effect),
            ("write tables", TxEffect::ImplicitCommit)
        );
    }

    #[test]
    fn it_says_what_all_of_it_does() {
        let script = |sql| script(Dialect::MySql, sql);
        let both = script("SELECT 1; DROP TABLE t");
        assert_eq!(both.text(), "SELECT 1; DROP TABLE t");
        assert!(both.changes_tables() && !both.may_change_database());
        let both = script("SELECT 1; USE shop");
        assert!(!both.changes_tables() && both.may_change_database());
        for (sql, expected) in [
            ("SELECT 1", [true, true, true]),
            ("SELECT 1; SELECT 2", [false, false, false]),
            ("SELECT ifnull(a, 1) FROM t", [true, true, false]),
            ("SELECT regexp_like(a, 'b') FROM t", [true, false, true]),
        ] {
            let script = script(sql);
            let again = DriverKind::ALL.map(|server| script.can_read_again(server));
            assert_eq!(again, expected, "{sql:?}");
        }
    }

    #[test]
    fn a_comment_is_nothing_to_run() {
        with_off_ui(|off| {
            let read = |dialect, sql| Script::analyse(dialect, sql, off);
            assert!(read(Dialect::MySql, "-- a\n;; /* b */").is_empty());
            assert!(read(Dialect::Postgres, "--a").is_empty());
            // Not a comment for MySQL.
            assert!(!read(Dialect::MySql, "--a").is_empty());
        });
    }
}
