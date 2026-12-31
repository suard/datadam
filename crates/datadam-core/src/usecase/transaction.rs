//! Transactions in a SQL tab. In manual-commit mode the tab starts a
//! transaction before the first run that changes data, and the user ends it
//! with Commit or Rollback. Reads alone never start one: with InnoDB a
//! transaction pins a snapshot, so later reads would show stale data.

use crate::domain::{ConnectionMode, Script};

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
    /// A statement failed and the server rolled back the open transaction
    /// (a deadlock, for one).
    RolledBack,
    /// The server ended the open transaction for a reason the script does
    /// not show (`SET autocommit = 1`, for one).
    Ended,
}

/// A finished run of a SQL tab.
#[derive(Clone, Copy, Debug)]
pub struct RunOutcome<'a> {
    /// The tab asked for `START TRANSACTION` before the script.
    pub began: bool,
    pub script: &'a Script,
    /// The whole script ran; a failed run stopped at some statement.
    pub ok: bool,
    /// Whether the server says a transaction is open after the run, if it
    /// could tell. The server's word beats what the script suggests.
    pub in_transaction: Option<bool>,
}

impl Transaction {
    /// Whether the tab must start a transaction before running `script`.
    ///
    /// Only in manual-commit mode, on a connection that allows writes, when
    /// nothing is open yet and the first statement that matters changes data.
    /// A script that starts its own transaction, sets transactions up, or
    /// begins with DDL that commits anyway or a statement that must run
    /// outside a transaction gets none. PostgreSQL's DDL commits nothing and
    /// does get one, and so does its `SET TRANSACTION`, which needs one.
    pub fn begins_before(&self, commit: CommitMode, mode: ConnectionMode, script: &Script) -> bool {
        if commit != CommitMode::Manual || !mode.allows_writes() || self.open {
            return false;
        }
        script.transaction().begins
    }

    /// Follows a finished run.
    pub fn after_run(&mut self, run: RunOutcome<'_>) -> Option<TxNotice> {
        let was_open = self.open;
        if run.began {
            self.start();
        }
        let mut notice = if run.ok {
            self.follow_script(run.script)
        } else {
            None
        };
        match run.in_transaction {
            None => {}
            Some(true) if !self.open => {
                // Opened by something the app did not follow: autocommit
                // off, or the user's BEGIN before the failing statement.
                self.open = true;
                self.statements = if run.ok {
                    run.script.transaction().data_changes
                } else {
                    0
                };
            }
            Some(true) => {}
            Some(false) if self.open => {
                if notice.is_none() {
                    notice = if run.ok {
                        (was_open || run.began).then_some(TxNotice::Ended)
                    } else {
                        ended_by_failed_run(run.script, was_open)
                    };
                }
                self.end();
            }
            Some(false) => {}
        }
        notice
    }

    /// Follows Commit or Rollback; `ok` says it succeeded. Returns whether
    /// it failed and yet the server ended the transaction, which then was
    /// rolled back.
    pub fn after_end(&mut self, ok: bool, in_transaction: Option<bool>) -> bool {
        match in_transaction {
            Some(true) => false,
            Some(false) => {
                self.end();
                !ok
            }
            None => {
                if ok {
                    self.end();
                }
                false
            }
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

    /// Follows a script that ran in full.
    fn follow_script(&mut self, script: &Script) -> Option<TxNotice> {
        let done = script.transaction().followed(self.open);
        let counted = if done.restarted { 0 } else { self.statements };
        self.open = done.open;
        self.statements = counted + done.statements;
        done.committed_by.map(|at| implicit(script, at))
    }
}

/// Why a failed run ended a transaction that was open before it: DDL in the
/// script commits even when it fails; a COMMIT or ROLLBACK of the user's
/// needs no word; otherwise the server rolled it back.
fn ended_by_failed_run(script: &Script, was_open: bool) -> Option<TxNotice> {
    let summary = script.transaction();
    if let Some(at) = summary.implicit_commit {
        return was_open.then(|| implicit(script, at));
    }
    (was_open && !summary.ends_one).then_some(TxNotice::RolledBack)
}

/// More of a statement than any notification shows.
const NAMED_CHARS: usize = 1_000;

fn implicit(script: &Script, at: usize) -> TxNotice {
    let statement = &script.statements()[at];
    // It can be megabytes long, and this is made on the UI thread.
    let statement = script.statement(statement).chars().take(NAMED_CHARS);
    TxNotice::ImplicitCommit {
        statement: statement.collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::Dialect;
    use crate::domain::sql::TxEffect;
    use ConnectionMode::{Cautious, Normal, ReadOnly};

    impl Transaction {
        // The MySQL tests from before there were dialects call this.
        fn needs_begin(&self, commit: CommitMode, mode: ConnectionMode, script: &str) -> bool {
            self.begins_before(commit, mode, read(Dialect::MySql, script))
        }
    }

    /// A script for as long as the tests run: a [`RunOutcome`] only borrows it.
    pub fn read(dialect: Dialect, sql: &str) -> &'static Script {
        Box::leak(Box::new(crate::testing::script(dialect, sql)))
    }

    #[test]
    fn a_notice_names_only_the_start_of_a_long_statement() {
        let long = format!("CREATE TABLE t (c INT) COMMENT '{}'", "é".repeat(10_000));
        let Some(TxNotice::ImplicitCommit { statement }) = open(0).after_run(ran(false, &long))
        else {
            panic!("a notice");
        };
        assert_eq!(statement.chars().count(), NAMED_CHARS);
        assert!(long.starts_with(&statement));
    }

    /// What the summary of a script stands for: each statement in turn.
    fn walk(mut tx: Transaction, script: &Script) -> (Transaction, Option<usize>) {
        let mut committed_by = None;
        for (at, stmt) in script.statements().iter().enumerate() {
            match stmt.transaction_effect {
                TxEffect::Begin if tx.open && script.dialect() == Dialect::Postgres => {}
                TxEffect::Begin => {
                    committed_by = if tx.open { Some(at) } else { committed_by };
                    tx.start();
                }
                TxEffect::Commit | TxEffect::Rollback => tx.end(),
                TxEffect::ImplicitCommit => {
                    committed_by = if tx.open { Some(at) } else { committed_by };
                    tx.end();
                }
                TxEffect::Standalone => {}
                TxEffect::None => tx.statements += usize::from(tx.open && stmt.changes_data),
            }
        }
        (tx, committed_by)
    }

    /// Every script of up to four of these statements.
    #[test]
    fn a_script_is_followed_as_its_statements_one_by_one() {
        const PARTS: [&str; 7] = [
            "BEGIN",
            "COMMIT",
            "ALTER TABLE t ADD c INT",
            "UPDATE t SET a = 1",
            "SELECT 1",
            "SET autocommit = 0",
            "VACUUM",
        ];
        let mut scripts = vec![String::new()];
        for from in 0..1 + 7 + 49 + 343 {
            for part in PARTS {
                scripts.push(format!("{}{part};", scripts[from]));
            }
        }
        for dialect in [Dialect::MySql, Dialect::Postgres] {
            for sql in &scripts {
                let script = crate::testing::script(dialect, sql);
                for before in [closed(), open(3)] {
                    let mut tx = before.clone();
                    let notice = tx.follow_script(&script);
                    let (expect, committed_by) = walk(before, &script);
                    assert_eq!(tx, expect, "{sql}");
                    let expect = committed_by.map(|at| implicit(&script, at));
                    assert_eq!(notice, expect, "{sql}");
                }
            }
        }
    }

    fn closed() -> Transaction {
        Transaction::default()
    }

    fn open(statements: usize) -> Transaction {
        Transaction {
            open: true,
            statements,
        }
    }

    /// A run whose transaction state the server did not report.
    fn ran(began: bool, script: &str) -> RunOutcome<'static> {
        RunOutcome {
            began,
            script: read(Dialect::MySql, script),
            ok: true,
            in_transaction: None,
        }
    }

    fn failed(began: bool, script: &str, in_transaction: Option<bool>) -> RunOutcome<'static> {
        RunOutcome {
            began,
            script: read(Dialect::MySql, script),
            ok: false,
            in_transaction,
        }
    }

    fn reported(began: bool, script: &str, in_transaction: bool) -> RunOutcome<'static> {
        RunOutcome {
            began,
            script: read(Dialect::MySql, script),
            ok: true,
            in_transaction: Some(in_transaction),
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
        assert!(tx.needs_begin(
            CommitMode::Manual,
            Normal,
            "SET @x = 1; UPDATE t SET a = @x WHERE id = 1"
        ));
    }

    #[test]
    fn reads_and_variables_never_begin() {
        assert!(!closed().needs_begin(CommitMode::Manual, Normal, "SELECT * FROM t"));
        assert!(!closed().needs_begin(CommitMode::Manual, Normal, "SET @x = 1; SELECT @x"));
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
    fn scripts_that_set_up_transactions_first_get_none() {
        let tx = closed();
        assert!(!tx.needs_begin(
            CommitMode::Manual,
            Normal,
            "SET TRANSACTION ISOLATION LEVEL SERIALIZABLE; START TRANSACTION; UPDATE t SET a = 1"
        ));
        assert!(!tx.needs_begin(
            CommitMode::Manual,
            Normal,
            "SET autocommit = 0; UPDATE t SET a = 1 WHERE id = 1"
        ));
    }

    #[test]
    fn a_begun_run_opens_and_counts_its_data_changes() {
        let mut tx = closed();
        let notice = tx.after_run(ran(
            true,
            "UPDATE t SET a = 1 WHERE id = 1; SELECT 1; SET @x = 2; DELETE FROM t WHERE id = 2",
        ));
        assert_eq!(notice, None);
        assert_eq!(tx, open(2));
        tx.after_run(reported(false, "INSERT INTO t VALUES (3)", true));
        assert_eq!(tx, open(3));
    }

    #[test]
    fn commit_and_rollback_typed_by_the_user_end_it() {
        let mut tx = open(2);
        tx.after_run(ran(false, "COMMIT"));
        assert_eq!(tx, closed());
        let mut tx = open(1);
        tx.after_run(reported(false, "rollback", false));
        assert_eq!(tx, closed());
    }

    #[test]
    fn begin_typed_by_the_user_opens_one_in_any_mode() {
        let mut tx = closed();
        tx.after_run(ran(false, "BEGIN; UPDATE t SET a = 1 WHERE id = 1"));
        assert_eq!(tx, open(1));
    }

    #[test]
    fn ddl_commits_the_open_transaction_and_says_so() {
        let mut tx = open(2);
        let notice = tx.after_run(reported(false, "ALTER TABLE t ADD c INT", false));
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
        assert_eq!(tx.after_run(ran(false, "CREATE TABLE t (id INT)")), None);
    }

    #[test]
    fn begin_inside_an_open_transaction_commits_it() {
        let mut tx = open(1);
        let notice = tx.after_run(ran(false, "START TRANSACTION"));
        assert!(matches!(notice, Some(TxNotice::ImplicitCommit { .. })));
        assert_eq!(tx, open(0));
    }

    #[test]
    fn without_a_report_a_failed_begun_run_leaves_the_transaction_open() {
        let mut tx = closed();
        tx.after_run(failed(true, "UPDATE t SET a = 1", None));
        assert_eq!(tx, open(0));
        let mut tx = open(2);
        tx.after_run(failed(false, "UPDATE t SET a = 1", None));
        assert_eq!(tx, open(2));
    }

    #[test]
    fn the_server_ending_a_transaction_after_an_error_is_a_rollback() {
        // A deadlock: InnoDB rolls back the whole transaction.
        let mut tx = open(3);
        let notice = tx.after_run(failed(
            false,
            "UPDATE t SET a = 1 WHERE id = 1",
            Some(false),
        ));
        assert_eq!(notice, Some(TxNotice::RolledBack));
        assert_eq!(tx, closed());
    }

    #[test]
    fn failed_ddl_still_commits_the_open_transaction() {
        let mut tx = open(2);
        let notice = tx.after_run(failed(false, "DROP TABLE missing", Some(false)));
        assert_eq!(
            notice,
            Some(TxNotice::ImplicitCommit {
                statement: "DROP TABLE missing".into()
            })
        );
        assert_eq!(tx, closed());
    }

    #[test]
    fn a_failed_run_that_committed_first_ends_quietly() {
        let mut tx = closed();
        let notice = tx.after_run(failed(
            true,
            "UPDATE t SET a = 1 WHERE id = 1; COMMIT; UPDATE bogus SET a = 1",
            Some(false),
        ));
        assert_eq!(notice, None);
        assert_eq!(tx, closed());
    }

    #[test]
    fn a_failed_begin_leaves_nothing_open() {
        // The session could not be opened, so the tab's own START TRANSACTION never ran.
        let mut tx = closed();
        assert_eq!(
            tx.after_run(failed(true, "UPDATE t SET a = 1", Some(false))),
            None
        );
        assert_eq!(tx, closed());
    }

    #[test]
    fn a_users_begin_before_a_failure_stays_open() {
        let mut tx = closed();
        tx.after_run(failed(
            false,
            "BEGIN; UPDATE a SET x = 1 WHERE id = 1; UPDATE bogus SET x = 1",
            Some(true),
        ));
        assert!(tx.open);
    }

    #[test]
    fn autocommit_off_opens_a_transaction_the_server_reports() {
        let mut tx = closed();
        tx.after_run(reported(
            false,
            "SET autocommit = 0; UPDATE t SET a = 1 WHERE id = 1",
            true,
        ));
        assert_eq!(tx, open(1));
    }

    #[test]
    fn the_server_ending_a_transaction_after_a_good_run_says_so() {
        let mut tx = open(1);
        let notice = tx.after_run(reported(false, "SET autocommit = 1", false));
        assert_eq!(notice, Some(TxNotice::Ended));
        assert_eq!(tx, closed());
    }

    #[test]
    fn ending_follows_the_server() {
        let mut tx = open(2);
        assert!(!tx.after_end(true, None));
        assert_eq!(tx, closed());

        // The commit failed and the server rolled back (a deadlock at commit).
        let mut tx = open(2);
        assert!(tx.after_end(false, Some(false)));
        assert_eq!(tx, closed());

        let mut tx = open(2);
        assert!(!tx.after_end(false, Some(true)));
        assert_eq!(tx, open(2));
        assert!(!tx.after_end(false, None));
        assert_eq!(tx, open(2));
    }
}

#[cfg(test)]
mod postgres_tests {
    use super::tests::read;
    use super::*;
    use crate::domain::Dialect;

    fn begins(script: &str) -> bool {
        Transaction::default().begins_before(
            CommitMode::Manual,
            ConnectionMode::Normal,
            read(Dialect::Postgres, script),
        )
    }

    fn open(statements: usize) -> Transaction {
        Transaction {
            open: true,
            statements,
        }
    }

    fn ran(script: &str, ok: bool, in_transaction: bool) -> RunOutcome<'static> {
        RunOutcome {
            began: false,
            script: read(Dialect::Postgres, script),
            ok,
            in_transaction: Some(in_transaction),
        }
    }

    #[test]
    fn ddl_begins_a_transaction() {
        for script in [
            "CREATE TABLE t (id int)",
            "SELECT 1; DROP TABLE t",
            "TRUNCATE t",
            "SET search_path = x; UPDATE t SET a = 1 WHERE id = 1",
        ] {
            assert!(begins(script), "{script:?}");
        }
    }

    /// Outside a transaction PostgreSQL ignores it with a warning, and what
    /// follows would commit at once.
    #[test]
    fn set_transaction_begins_one() {
        for script in [
            "SET TRANSACTION ISOLATION LEVEL SERIALIZABLE",
            "set local transaction read only; SELECT 1",
            "SET SESSION TRANSACTION READ WRITE",
            "SELECT 1; SET TRANSACTION READ WRITE; DELETE FROM t",
        ] {
            assert!(begins(script), "{script:?}");
        }
        for script in [
            "SET SESSION CHARACTERISTICS AS TRANSACTION READ WRITE; DELETE FROM t",
            "SET SESSION default_transaction_read_only = off; DELETE FROM t",
            "VACUUM; SET TRANSACTION READ WRITE",
            "SET search_path = transaction",
        ] {
            assert!(!begins(script), "{script:?}");
        }
        let auto = Transaction::default().begins_before(
            CommitMode::Auto,
            ConnectionMode::Normal,
            read(Dialect::Postgres, "SET TRANSACTION READ WRITE"),
        );
        assert!(!auto);
    }

    #[test]
    fn set_transaction_is_no_change_to_count() {
        let mut tx = Transaction::default();
        let mut run = ran("SET TRANSACTION READ WRITE", true, true);
        run.began = true;
        assert_eq!(tx.after_run(run), None);
        assert_eq!(tx, open(0));
    }

    #[test]
    fn a_standalone_statement_first_begins_none() {
        for script in [
            "VACUUM t",
            "CLUSTER; DELETE FROM t",
            "ALTER DATABASE d SET TABLESPACE s",
            "ALTER TABLE t DETACH PARTITION p CONCURRENTLY",
            "CREATE DATABASE d; CREATE TABLE t (id int)",
            "SELECT 1; CREATE INDEX CONCURRENTLY i ON t (a); DELETE FROM t",
            "SET default_transaction_isolation = 'serializable'; DELETE FROM t",
            "BEGIN; DELETE FROM t",
            "SELECT 1",
        ] {
            assert!(!begins(script), "{script:?}");
        }
    }

    #[test]
    fn ddl_in_a_transaction_counts_and_commits_nothing() {
        let mut tx = Transaction::default();
        let mut run = ran(
            "CREATE TABLE t (id int); INSERT INTO t VALUES (1)",
            true,
            true,
        );
        run.began = true;
        assert_eq!(tx.after_run(run), None);
        assert_eq!(tx, open(2));
        assert_eq!(tx.after_run(ran("DROP TABLE t", true, true)), None);
        assert_eq!(tx, open(3));
    }

    #[test]
    fn begin_in_an_open_transaction_changes_nothing() {
        let mut tx = open(2);
        assert_eq!(tx.after_run(ran("BEGIN", true, true)), None);
        assert_eq!(tx, open(2));
    }

    #[test]
    fn begin_opens_and_end_or_abort_closes() {
        for end in ["END", "ABORT", "PREPARE TRANSACTION 'x'"] {
            let mut tx = Transaction::default();
            tx.after_run(ran("BEGIN; UPDATE t SET a = 1", true, true));
            assert_eq!(tx, open(1));
            assert_eq!(tx.after_run(ran(end, true, false)), None, "{end}");
            assert_eq!(tx, Transaction::default(), "{end}");
        }
    }

    #[test]
    fn a_failed_statement_leaves_the_transaction_open() {
        for script in ["UPDATE bogus SET a = 1", "DROP TABLE bogus", "VACUUM"] {
            let mut tx = open(2);
            assert_eq!(tx.after_run(ran(script, false, true)), None);
            assert_eq!(tx, open(2));
        }
    }

    #[test]
    fn a_standalone_statement_opens_nothing() {
        let mut tx = Transaction::default();
        assert_eq!(tx.after_run(ran("VACUUM", true, false)), None);
        assert_eq!(tx, Transaction::default());
    }
}
