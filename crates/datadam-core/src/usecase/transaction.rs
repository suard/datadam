//! Transactions in a SQL tab. In manual-commit mode the tab starts a
//! transaction before the first run that changes data, and the user ends it
//! with Commit or Rollback. Reads alone never start one: with InnoDB a
//! transaction pins a snapshot, so later reads would show stale data.

use crate::domain::ConnectionMode;
use crate::domain::sql::{self, TxEffect};

/// Whether a SQL tab commits every statement or waits for the user.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CommitMode {
    /// Every statement commits on its own (MySQL's default).
    Auto,
    /// Changes wait for Commit or Rollback.
    #[default]
    Manual,
}

/// The transaction of one SQL tab, as far as the app can tell.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Transaction {
    /// A transaction is open on the tab's session.
    pub open: bool,
    /// Statements that changed data since it was opened.
    pub statements: usize,
}

/// What a run did to the transaction that the user should hear about.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TxNotice {
    /// `statement` committed the open transaction implicitly (DDL and the like).
    ImplicitCommit { statement: String },
}

impl Transaction {
    /// Whether the tab must start a transaction before running `script`.
    ///
    /// Only in manual-commit mode, on a connection that allows writes, when
    /// nothing is open yet and the first statement that matters is one that
    /// changes data inside a transaction. A script that starts its own
    /// transaction, or begins with DDL (which commits anyway), gets none.
    pub fn needs_begin(&self, commit: CommitMode, mode: ConnectionMode, script: &str) -> bool {
        if commit != CommitMode::Manual || !mode.allows_writes() || self.open {
            return false;
        }
        for range in sql::split_statements(script) {
            let stmt = &script[range];
            match sql::transaction_effect(stmt) {
                TxEffect::None if sql::is_write(stmt) => return true,
                TxEffect::None => {}
                _ => return false,
            }
        }
        false
    }

    /// Follows `script` after it ran successfully. `began` says the tab sent
    /// `START TRANSACTION` before it.
    pub fn after_run(&mut self, began: bool, script: &str) -> Option<TxNotice> {
        if began {
            self.start();
        }
        let mut notice = None;
        for range in sql::split_statements(script) {
            let stmt = &script[range];
            match sql::transaction_effect(stmt) {
                TxEffect::Begin => {
                    // Starting a transaction commits the one that is open.
                    if self.open {
                        notice = Some(implicit(stmt));
                    }
                    self.start();
                }
                TxEffect::Commit | TxEffect::Rollback => self.end(),
                TxEffect::ImplicitCommit => {
                    if self.open {
                        notice = Some(implicit(stmt));
                    }
                    self.end();
                }
                TxEffect::None => {
                    if self.open && sql::is_write(stmt) {
                        self.statements += 1;
                    }
                }
            }
        }
        notice
    }

    /// Follows a run that failed. The server stops at the failing statement
    /// and keeps what ran before it, so an open transaction stays open; one the
    /// tab started for this run is open too.
    pub fn after_failed_run(&mut self, began: bool) {
        if began {
            self.start();
        }
    }

    /// The transaction ended: committed, rolled back, or its session is gone.
    pub fn end(&mut self) {
        *self = Self::default();
    }

    fn start(&mut self) {
        self.open = true;
        self.statements = 0;
    }
}

fn implicit(statement: &str) -> TxNotice {
    TxNotice::ImplicitCommit {
        statement: statement.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ConnectionMode::{Cautious, Normal, ReadOnly};

    fn closed() -> Transaction {
        Transaction::default()
    }

    fn open(statements: usize) -> Transaction {
        Transaction {
            open: true,
            statements,
        }
    }

    #[test]
    fn manual_mode_begins_before_the_first_write() {
        let tx = closed();
        assert!(tx.needs_begin(
            CommitMode::Manual,
            Normal,
            "UPDATE t SET a = 1 WHERE id = 1"
        ));
        assert!(tx.needs_begin(
            CommitMode::Manual,
            Cautious,
            "SELECT 1; DELETE FROM t WHERE id = 1"
        ));
    }

    #[test]
    fn reads_never_begin() {
        assert!(!closed().needs_begin(CommitMode::Manual, Normal, "SELECT * FROM t"));
    }

    #[test]
    fn auto_mode_and_read_only_never_begin() {
        let w = "DELETE FROM t WHERE id = 1";
        assert!(!closed().needs_begin(CommitMode::Auto, Normal, w));
        assert!(!closed().needs_begin(CommitMode::Manual, ReadOnly, w));
    }

    #[test]
    fn an_open_transaction_is_not_begun_again() {
        assert!(!open(1).needs_begin(CommitMode::Manual, Normal, "DELETE FROM t WHERE id = 1"));
    }

    #[test]
    fn scripts_with_their_own_transaction_or_ddl_first_get_none() {
        let tx = closed();
        assert!(!tx.needs_begin(CommitMode::Manual, Normal, "BEGIN; UPDATE t SET a = 1"));
        assert!(!tx.needs_begin(CommitMode::Manual, Normal, "ALTER TABLE t ADD c INT"));
        assert!(!tx.needs_begin(CommitMode::Manual, Normal, "SELECT 1; COMMIT"));
    }

    #[test]
    fn a_begun_run_opens_and_counts_its_writes() {
        let mut tx = closed();
        let notice = tx.after_run(
            true,
            "UPDATE t SET a = 1 WHERE id = 1; SELECT 1; DELETE FROM t WHERE id = 2",
        );
        assert_eq!(notice, None);
        assert_eq!(tx, open(2));
        tx.after_run(false, "INSERT INTO t VALUES (3)");
        assert_eq!(tx, open(3));
    }

    #[test]
    fn commit_and_rollback_typed_by_the_user_end_it() {
        let mut tx = open(2);
        tx.after_run(false, "COMMIT");
        assert_eq!(tx, closed());
        let mut tx = open(1);
        tx.after_run(false, "rollback");
        assert_eq!(tx, closed());
    }

    #[test]
    fn begin_typed_by_the_user_opens_one_in_any_mode() {
        let mut tx = closed();
        tx.after_run(false, "BEGIN; UPDATE t SET a = 1 WHERE id = 1");
        assert_eq!(tx, open(1));
    }

    #[test]
    fn ddl_commits_the_open_transaction_and_says_so() {
        let mut tx = open(2);
        let notice = tx.after_run(false, "ALTER TABLE t ADD c INT");
        assert_eq!(
            notice,
            Some(TxNotice::ImplicitCommit {
                statement: "ALTER TABLE t ADD c INT".into()
            })
        );
        assert_eq!(tx, closed());
    }

    #[test]
    fn ddl_without_an_open_transaction_says_nothing() {
        let mut tx = closed();
        assert_eq!(tx.after_run(false, "CREATE TABLE t (id INT)"), None);
    }

    #[test]
    fn begin_inside_an_open_transaction_commits_it() {
        let mut tx = open(1);
        let notice = tx.after_run(false, "START TRANSACTION");
        assert!(matches!(notice, Some(TxNotice::ImplicitCommit { .. })));
        assert_eq!(tx, open(0));
    }

    #[test]
    fn a_failed_begun_run_leaves_the_transaction_open() {
        let mut tx = closed();
        tx.after_failed_run(true);
        assert_eq!(tx, open(0));
        let mut tx = open(2);
        tx.after_failed_run(false);
        assert_eq!(tx, open(2));
    }
}
