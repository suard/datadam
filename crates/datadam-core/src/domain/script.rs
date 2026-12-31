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

/// More than this of a line is not shown.
const LINE_CHARS: usize = 300;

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
        let statements: Vec<_> = ranges.into_iter().map(facts).collect();
        Self {
            text: sql.into(),
            dialect,
            transaction: TxSummary::of(dialect, &statements),
            changes_tables: statements.iter().any(|s| s.changes_tables),
            statements,
            can_read_again: DriverKind::ALL.map(|server| sql::can_read_again(server, sql)),
            may_change_database: sql::may_change_database(sql),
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
        })
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    /// Its first line, for the screen: at most 300 characters.
    pub fn first_line(&self) -> &str {
        let end = self.text.char_indices().nth(LINE_CHARS);
        let start = &self.text[..end.map_or(self.text.len(), |(at, _)| at)];
        start.lines().next().unwrap_or_default()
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

    /// Whether it is one query that can simply be asked again.
    pub(crate) fn can_read_again(&self, server: DriverKind) -> bool {
        let mut all = DriverKind::ALL.iter().zip(self.can_read_again);
        all.any(|(s, again)| *s == server && again)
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

    /// The strings in some Rust code.
    fn strings_in(code: &str) -> Vec<String> {
        let mut found = Vec::new();
        let mut rest = code;
        while let Some(quote) = rest.find('"') {
            let before = &rest[..quote];
            let hashes = before.len() - before.trim_end_matches('#').len();
            let raw = before.trim_end_matches('#').ends_with('r');
            rest = &rest[quote + 1..];
            if raw {
                let end = format!("\"{}", "#".repeat(hashes));
                let (string, after) = rest.split_once(&end).expect("the end of a string");
                found.push(string.into());
                rest = after;
                continue;
            }
            let mut string = String::new();
            let mut chars = rest.char_indices();
            while let Some((at, c)) = chars.next() {
                match c {
                    '"' => {
                        rest = &rest[at + 1..];
                        break;
                    }
                    '\\' => match chars.next().expect("an escape").1 {
                        'n' => string.push('\n'),
                        'r' => string.push('\r'),
                        't' => string.push('\t'),
                        c => string.push(c),
                    },
                    c => string.push(c),
                }
            }
            found.push(string);
        }
        found
    }

    fn agrees(dialect: Dialect, sql: &str) {
        let script = script(dialect, sql);
        let of = |which: fn(&StatementFacts) -> bool| -> Vec<&str> {
            let facts = script.statements().iter().filter(|s| which(s));
            facts.map(|s| script.statement(s)).collect()
        };
        let ranges = sql::split_statements(dialect, sql);
        let all: Vec<&str> = ranges.into_iter().map(|r| &sql[r]).collect();
        let that = |which: fn(Dialect, &str) -> bool| -> Vec<&str> {
            all.iter().copied().filter(|s| which(dialect, s)).collect()
        };
        assert_eq!(script.text(), sql);
        assert_eq!(script.is_empty(), all.is_empty(), "{sql:?}");
        assert_eq!(of(|_| true), all, "{sql:?}");
        let writes = sql::write_statements(dialect, sql);
        assert_eq!(of(|s| s.is_write), writes, "{sql:?}");
        let unbounded = sql::unbounded_writes(dialect, sql);
        assert_eq!(of(|s| s.is_unbounded_write), unbounded, "{sql:?}");
        assert_eq!(of(|s| s.changes_data), that(sql::changes_data), "{sql:?}");
        let needs = that(sql::needs_transaction);
        assert_eq!(of(|s| s.needs_transaction), needs, "{sql:?}");
        let configures = that(sql::configures_transactions);
        assert_eq!(of(|s| s.configures_transactions), configures, "{sql:?}");
        for facts in script.statements() {
            let effect = sql::transaction_effect(dialect, script.statement(facts));
            assert_eq!(facts.transaction_effect, effect, "{sql:?}");
        }
        let tables = sql::changes_tables(dialect, sql);
        assert_eq!(script.changes_tables(), tables, "{sql:?}");
        for server in DriverKind::ALL {
            let again = sql::can_read_again(server, sql);
            assert_eq!(script.can_read_again(server), again, "{sql:?}");
        }
        let database = sql::may_change_database(sql);
        assert_eq!(script.may_change_database(), database, "{sql:?}");
    }

    /// Every statement in the tests of `sql.rs`, alone and in a script.
    #[test]
    fn it_says_the_same_as_the_functions() {
        let (_, tests) = include_str!("sql.rs").split_once("#[cfg(test)]").unwrap();
        // One quote that starts no string.
        let all = strings_in(&tests.replace(r#"b'"'"#, ""));
        for known in [
            "BEGIN NOT ATOMIC EXECUTE IMMEDIATE 'USE p_prod'; END",
            "-- go\nUSE shop",
            r"SELECT 'a\'; DELETE FROM t; --'",
            r#"SELECT pg_catalog.U&"!0073et_config" /**/ UESCAPE '!' ('a.b', 'c', false)"#,
            "ALTER SYSTEM RESET ALL",
        ] {
            assert!(all.iter().any(|sql| sql == known), "{known:?}");
        }
        for dialect in [Dialect::MySql, Dialect::Postgres] {
            for sql in &all {
                agrees(dialect, sql);
                agrees(dialect, &format!("SELECT 1; {sql};\nDELETE FROM t"));
            }
            agrees(dialect, &all.join(";\n"));
        }
    }

    #[test]
    fn the_first_line_is_short() {
        let line = |sql: &str| script(Dialect::MySql, sql).first_line().to_string();
        assert_eq!(line(""), "");
        assert_eq!(line("SELECT 1"), "SELECT 1");
        assert_eq!(line("SELECT 1\r\nFROM t"), "SELECT 1");
        assert_eq!(line(&"é".repeat(301)), "é".repeat(300));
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
