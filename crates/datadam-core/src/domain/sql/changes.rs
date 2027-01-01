//! What a statement changes: data, tables, or the database it is in.

use super::guard::{POSTGRES_READ_STARTS, READ_STARTS};
use super::parts::{parts, top_level_words};
use super::{Dialect, TxEffect, is_write, split_statements, transaction_effect};

/// Whether a statement changes table data, the kind of change a transaction
/// can roll back. Narrower than [`is_write`]: `SET`, `KILL`, DDL and the like
/// are not counted. An executable comment counts, as it may hide anything.
///
/// PostgreSQL can roll back DDL too, so there it counts, except for what
/// cannot run in a transaction at all.
pub fn changes_data(dialect: Dialect, statement: &str) -> bool {
    if !is_write(dialect, statement) {
        return false;
    }
    if dialect == Dialect::Postgres {
        return transaction_effect(dialect, statement) != TxEffect::Standalone
            && parts(statement).first().is_some_and(|p| {
                p.is("(")
                    || p.is_any(POSTGRES_READ_STARTS)
                    || p.is_any(DATA_CHANGES)
                    || p.is_any(POSTGRES_CHANGES)
            });
    }
    match top_level_words(dialect, statement).first() {
        None => true,
        Some(w) => DATA_CHANGES.contains(&w.as_str()) || READ_STARTS.contains(&w.as_str()),
    }
}

const DATA_CHANGES: &[&str] = &[
    "INSERT", "UPDATE", "DELETE", "REPLACE", "LOAD", "CALL", "EXECUTE",
];

/// Whether a script can change which tables there are, or their columns.
pub fn changes_tables(dialect: Dialect, sql: &str) -> bool {
    split_statements(dialect, sql).into_iter().any(|range| {
        let words = top_level_words(dialect, &sql[range]);
        let first = words.first().map(String::as_str);
        matches!(first, Some("CREATE" | "ALTER" | "DROP" | "RENAME"))
    })
}

/// What a PostgreSQL transaction can roll back on top of [`DATA_CHANGES`].
const POSTGRES_CHANGES: &[&str] = &[
    "MERGE", "TRUNCATE", "COPY", "DO", "CREATE", "ALTER", "DROP", "GRANT", "REVOKE", "COMMENT",
    "REFRESH", "REINDEX", "IMPORT", "REASSIGN", "SECURITY",
];

/// Whether a script may bring a MySQL or MariaDB session in another database,
/// or in none. What is not certain counts as a yes: it looks at the bare words,
/// also in strings and comments. What is a string depends on the server's
/// `sql_mode`, and a string or a comment can hold SQL that runs.
pub fn may_change_database(script: &str) -> bool {
    let is_part = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
    // Each word with what is behind it.
    let words: Vec<(String, &str)> = script
        .split(|c| !is_part(c))
        .filter(|word| !word.is_empty())
        .map(|word| {
            let end = word.as_ptr() as usize - script.as_ptr() as usize + word.len();
            (word.to_ascii_uppercase(), script[end..].trim_start())
        })
        .collect();
    let starts_with = |text: &str, word: &str| {
        let start = text.get(..word.len());
        start.is_some_and(|start| start.eq_ignore_ascii_case(word))
            && !text[word.len()..].starts_with(is_part)
    };
    let last_database = words
        .iter()
        .rposition(|(w, _)| w == "DATABASE" || w == "SCHEMA");
    let may = |(i, (word, after)): (usize, &(String, &str))| match word.as_str() {
        // An index hint names no database.
        "USE" => !starts_with(after, "INDEX") && !starts_with(after, "KEY"),
        "EXECUTE" | "CALL" | "SQL_MODE" => true,
        // `CREATE OR REPLACE DATABASE` drops it first.
        "DROP" | "REPLACE" => last_database.is_some_and(|last| last > i),
        // A block instead of a transaction: it can call a procedure without
        // `CALL`.
        "BEGIN" => !after.is_empty() && !after.starts_with(';') && !starts_with(after, "WORK"),
        _ => false,
    };
    // The server runs what is in such a comment.
    let hidden = script.contains("/*!") || script.contains("/*M!");
    hidden || words.iter().enumerate().any(may) || has_block(script)
}

/// Whether a statement is a block like `IF … END IF`, outside a procedure.
fn has_block(script: &str) -> bool {
    split_statements(Dialect::MySql, script)
        .into_iter()
        .any(|range| {
            let words = top_level_words(Dialect::MySql, &script[range]);
            let first = words.first().map(String::as_str);
            matches!(
                first,
                Some("IF" | "CASE" | "LOOP" | "REPEAT" | "WHILE" | "FOR" | "DECLARE")
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::sql::testing::ends_in_time;

    fn changes_data(sql: &str) -> bool {
        super::changes_data(Dialect::MySql, sql)
    }

    #[test]
    fn only_a_few_statements_can_change_the_database() {
        for sql in [
            "USE shop",
            "use `shop`",
            "-- go\nUSE shop",
            "/*! USE shop */",
            "/*M! USE shop */",
            "EXECUTE IMMEDIATE 'USE shop'",
            "CALL p()",
            "DROP DATABASE shop",
            "drop schema if exists shop",
            "DROP /* it */ DATABASE shop",
            "CREATE OR REPLACE DATABASE shop",
            // Hidden from who reads the first word of a statement.
            "SET STATEMENT max_statement_time=5 FOR USE p_prod",
            "BEGIN NOT ATOMIC EXECUTE IMMEDIATE 'USE p_prod'; END",
            "IF 1 THEN EXECUTE IMMEDIATE 'USE p_prod'; END IF",
            "IF 1 THEN DROP DATABASE shop; END IF",
            // With the mode ORACLE this calls `p`.
            "BEGIN p(); END",
            "IF 1 THEN p(); END IF",
            "SELECT 1; WHILE x DO p(); END WHILE",
            // Here the server sees other strings than Datadam does.
            "SET sql_mode='NO_BACKSLASH_ESCAPES'; SELECT '\\'; USE p_prod; SELECT 'a'",
            "SELECT '\\'; USE p_prod; SELECT 'a'",
            "SET sql_mode = 'ORACLE'",
            "SELECT 'USE shop'",
            "SELECT * FROM t USE/**/INDEX (a)",
            "USE `index`",
        ] {
            assert!(may_change_database(sql), "{sql:?}");
        }
        for sql in [
            "SELECT * FROM t USE INDEX (a)",
            "SELECT * FROM t use key for join (a)",
            "SELECT used, user, call_id FROM t",
            "SELECT DATABASE(); DROP TABLE t",
            "SELECT CASE WHEN a THEN 1 END, IF(a, 1, 2) FROM t",
            "BEGIN; UPDATE t SET a = 1; COMMIT",
            "BEGIN WORK; REPLACE INTO t VALUES (1)",
            "BEGIN",
            "",
            "DROP TABLE t",
            "UPDATE t SET a = 1",
            "CREATE DATABASE shop",
        ] {
            assert!(!may_change_database(sql), "{sql:?}");
        }
    }

    #[test]
    fn a_long_script_is_read_once_for_a_change_of_database() {
        for statement in ["REPLACE INTO t VALUES (1);", "DROP TABLE t;"] {
            let script = statement.repeat(150_000);
            let with_end = format!("{script} DROP SCHEMA s");
            assert!(!ends_in_time(statement, move || may_change_database(
                &script
            )));
            assert!(ends_in_time(statement, move || may_change_database(
                &with_end
            )));
        }
    }

    #[test]
    fn knows_which_scripts_change_tables() {
        for dialect in [Dialect::MySql, Dialect::Postgres] {
            let changes = |sql| super::changes_tables(dialect, sql);
            assert!(changes("SELECT 1; /* a */ create table t (a int)"));
            assert!(changes("ALTER TABLE t ADD b int"));
            assert!(!changes("SELECT 'DROP TABLE t'; INSERT INTO t VALUES (1)"));
        }
    }

    #[test]
    fn only_data_changes_count_as_changing_data() {
        for w in [
            "INSERT INTO t VALUES (1)",
            "update t set a = 1",
            "DELETE FROM t WHERE id = 1",
            "REPLACE INTO t VALUES (1)",
            "LOAD DATA INFILE 'x' INTO TABLE t",
            "CALL p()",
            "WITH x AS (SELECT 1) DELETE FROM t",
            "/*! DELETE FROM t */",
        ] {
            assert!(changes_data(w), "{w}");
        }
        for r in [
            "SELECT * FROM t",
            "SET @x = 1",
            "SET NAMES utf8mb4",
            "SHOW TABLES",
            "USE shop",
            "KILL 12",
            "ALTER TABLE t ADD c INT",
            "",
        ] {
            assert!(!changes_data(r), "{r}");
        }
    }
}
