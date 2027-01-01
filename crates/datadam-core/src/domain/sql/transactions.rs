//! What a statement does to a transaction.

use super::guard::is_write_mysql;
use super::parts::{Part, parts, top_level_words};
use super::{Dialect, DriverKind, is_write, split_statements};
use crate::domain::calls::calls_only_known;

/// Whether `sql` is one statement that never commits by itself: not a `CALL`,
/// for one, or anything that is not known.
pub fn cannot_commit(dialect: Dialect, sql: &str) -> bool {
    let [range] = &split_statements(dialect, sql)[..] else {
        return false;
    };
    let words = top_level_words(dialect, &sql[range.clone()]);
    words.first().is_some_and(|w| {
        matches!(
            w.as_str(),
            "SELECT" | "WITH" | "INSERT" | "UPDATE" | "DELETE" | "REPLACE" | "MERGE"
        )
    })
}

/// Whether something of a script can be kept although it broke off, nobody knows
/// where, and its session ended. `open` says that it began in a transaction. What
/// is not certain counts as a yes.
pub fn may_have_committed(server: DriverKind, script: &str, mut open: bool) -> bool {
    let dialect = server.dialect();
    // The server runs what is in such a comment.
    if dialect == Dialect::MySql && (script.contains("/*!") || script.contains("/*M!")) {
        return true;
    }
    for range in split_statements(dialect, script) {
        let statement = &script[range];
        let kept = match transaction_effect(dialect, statement) {
            TxEffect::Commit | TxEffect::ImplicitCommit => true,
            TxEffect::Begin => {
                // In MySQL it commits the one that is open.
                let kept = open && dialect == Dialect::MySql;
                open = true;
                kept
            }
            TxEffect::Rollback => {
                open = false;
                false
            }
            TxEffect::Standalone => !open,
            // PostgreSQL refuses a COMMIT of a procedure in a transaction.
            TxEffect::None if open => dialect == Dialect::MySql && !stays_in_transaction(statement),
            TxEffect::None => {
                !is_of_session(dialect, statement)
                    && (is_write(dialect, statement) || !calls_only_known(server, statement))
            }
        };
        if kept {
            return true;
        }
    }
    false
}

/// Whether MySQL and MariaDB surely commit nothing at this statement, which is no
/// `COMMIT` or `ROLLBACK`.
fn stays_in_transaction(statement: &str) -> bool {
    const STAY: &[&str] = &[
        "INSERT",
        "UPDATE",
        "DELETE",
        "REPLACE",
        "DO",
        "SAVEPOINT",
        "RELEASE",
        // To a savepoint.
        "ROLLBACK",
    ];
    let words = top_level_words(Dialect::MySql, statement);
    let word = |i: usize| words.get(i).map_or("", String::as_str);
    match (word(0), word(1)) {
        ("LOAD", "DATA" | "XML") | ("CREATE" | "DROP", "TEMPORARY") => true,
        ("SET", _) => {
            is_of_session(Dialect::MySql, statement)
                && !configures_transactions(Dialect::MySql, statement)
        }
        (first, _) => STAY.contains(&first) || !is_write_mysql(statement),
    }
}

/// Whether a statement only sets something for its session, which is gone.
fn is_of_session(dialect: Dialect, statement: &str) -> bool {
    const FOR_MORE: &[&str] = &[
        "GLOBAL",
        "PERSIST",
        "PERSIST_ONLY",
        "PASSWORD",
        "STATEMENT",
        "DEFAULT",
    ];
    let words = top_level_words(dialect, statement);
    let for_more = |w: &String| {
        let name = w.trim_start_matches('@');
        FOR_MORE.contains(&name.split('.').next().unwrap_or(name))
    };
    words.first().is_some_and(|w| w == "SET")
        && (dialect == Dialect::Postgres || !words.iter().any(for_more))
}

/// Whether a statement sets how transactions work: `SET [SESSION]
/// TRANSACTION …`, and `SET autocommit = …` or, for PostgreSQL, `SET
/// default_transaction_… = …`. Such a statement must run outside a
/// transaction the app starts on its own.
pub fn configures_transactions(dialect: Dialect, statement: &str) -> bool {
    if dialect == Dialect::Postgres {
        if needs_transaction(dialect, statement) {
            return false;
        }
        let parts = parts(statement);
        return parts.first().is_some_and(|p| p.is("SET"))
            && parts.iter().any(|p| {
                let name = p.text.trim_matches('"').to_ascii_uppercase();
                p.is("TRANSACTION") || name.starts_with("DEFAULT_TRANSACTION_")
            });
    }
    let words = top_level_words(dialect, statement);
    if words.first().map(String::as_str) != Some("SET") {
        return false;
    }
    words[1..].iter().any(|w| {
        let name = w.trim_start_matches('@');
        name == "TRANSACTION" || name.rsplit('.').next() == Some("AUTOCOMMIT")
    })
}

/// Whether a statement only does something inside a transaction: PostgreSQL's
/// `SET TRANSACTION …`, which sets up the one that is open and is ignored with
/// a warning when there is none. In MySQL it is about the next transaction.
pub fn needs_transaction(dialect: Dialect, statement: &str) -> bool {
    let words = top_level_words(dialect, statement);
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    dialect == Dialect::Postgres
        && matches!(
            words[..],
            ["SET", "TRANSACTION", ..] | ["SET", "LOCAL" | "SESSION", "TRANSACTION", ..]
        )
}

/// What a statement does to an open transaction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TxEffect {
    /// Nothing: it runs inside the transaction (or outside one).
    None,
    /// `BEGIN` or `START TRANSACTION`.
    Begin,
    /// `COMMIT`, and in PostgreSQL `PREPARE TRANSACTION`, which also ends the
    /// session's transaction.
    Commit,
    /// `ROLLBACK` (not to a savepoint).
    Rollback,
    /// A statement that MySQL and MariaDB commit implicitly, together with
    /// whatever was open: DDL, `GRANT`, `LOCK TABLES` and the like.
    ImplicitCommit,
    /// A statement that PostgreSQL refuses inside a transaction, such as
    /// `VACUUM` or `CREATE DATABASE`.
    Standalone,
}

/// How `statement` affects a transaction.
pub fn transaction_effect(dialect: Dialect, statement: &str) -> TxEffect {
    match dialect {
        Dialect::MySql => transaction_effect_mysql(statement),
        Dialect::Postgres => transaction_effect_postgres(statement),
    }
}

/// Never [`TxEffect::ImplicitCommit`]: PostgreSQL has DDL in transactions.
fn transaction_effect_postgres(statement: &str) -> TxEffect {
    let words = top_level_words(Dialect::Postgres, statement);
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    match words[..] {
        ["BEGIN", ..] | ["START", "TRANSACTION", ..] => TxEffect::Begin,
        ["COMMIT" | "ROLLBACK", "PREPARED", ..]
        | ["VACUUM", ..]
        | ["ALTER", "SYSTEM", ..]
        | ["CREATE" | "DROP", "DATABASE" | "TABLESPACE", ..]
        | ["CREATE" | "DROP", "INDEX", "CONCURRENTLY", ..]
        | ["CREATE", "UNIQUE", "INDEX", "CONCURRENTLY", ..]
        | ["REINDEX", "DATABASE" | "SYSTEM" | "SCHEMA", ..]
        | ["DISCARD", "ALL", ..] => TxEffect::Standalone,
        ["REINDEX", ..] if reindexes_concurrently(statement) => TxEffect::Standalone,
        // A prepared statement that is called `transaction`.
        ["PREPARE", "TRANSACTION", "AS", ..] => TxEffect::None,
        ["CLUSTER", ..] if clusters_everything(statement) => TxEffect::Standalone,
        ["ALTER", "DATABASE", ..] if words.windows(2).any(|w| w == ["SET", "TABLESPACE"]) => {
            TxEffect::Standalone
        }
        ["ALTER", "TABLE", .., "CONCURRENTLY"]
            if words.windows(2).any(|w| w == ["DETACH", "PARTITION"]) =>
        {
            TxEffect::Standalone
        }
        ["COMMIT" | "END", ..] | ["PREPARE", "TRANSACTION", ..] => TxEffect::Commit,
        ["ROLLBACK" | "ABORT", "TO", ..] | ["ROLLBACK" | "ABORT", _, "TO", ..] => TxEffect::None,
        ["ROLLBACK" | "ABORT", ..] => TxEffect::Rollback,
        _ => TxEffect::None,
    }
}

/// Whether a `REINDEX` says `CONCURRENTLY`, as a word or as an option in
/// parentheses. An option can also be switched off, and the last one counts.
fn reindexes_concurrently(statement: &str) -> bool {
    let parts = parts(statement);
    if parts.iter().any(|p| p.depth == 0 && p.is("CONCURRENTLY")) {
        return true;
    }
    let is_option = |p: &Part| p.depth > 0 && p.names("concurrently");
    parts.iter().rposition(is_option).is_some_and(|i| {
        !parts.get(i + 1).is_some_and(|value| {
            let value = value.text.trim_matches(['\'', '"']);
            ["false", "off", "0"]
                .iter()
                .any(|off| value.eq_ignore_ascii_case(off))
        })
    })
}

/// Whether a `CLUSTER` names no table, and so does every table in turn.
fn clusters_everything(statement: &str) -> bool {
    parts(statement)[1..]
        .iter()
        .all(|p| p.depth > 0 || p.is_any(&["VERBOSE", "(", ")"]))
}

fn transaction_effect_mysql(statement: &str) -> TxEffect {
    let words = top_level_words(Dialect::MySql, statement);
    let word = |i: usize| words.get(i).map(String::as_str);
    match word(0) {
        // `BEGIN NOT ATOMIC` starts a compound statement, not a transaction.
        Some("BEGIN") if word(1) != Some("NOT") => TxEffect::Begin,
        Some("START") if word(1) == Some("TRANSACTION") => TxEffect::Begin,
        Some("COMMIT") => TxEffect::Commit,
        Some("ROLLBACK") if word(1) != Some("TO") && word(2) != Some("TO") => TxEffect::Rollback,
        Some("CREATE" | "DROP") if word(1) == Some("TEMPORARY") => TxEffect::None,
        Some(
            "ALTER" | "CREATE" | "DROP" | "TRUNCATE" | "RENAME" | "GRANT" | "REVOKE" | "LOCK"
            | "UNLOCK" | "ANALYZE" | "OPTIMIZE" | "REPAIR",
        ) => TxEffect::ImplicitCommit,
        _ => TxEffect::None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn configures_transactions(sql: &str) -> bool {
        super::configures_transactions(Dialect::MySql, sql)
    }

    fn transaction_effect(sql: &str) -> TxEffect {
        super::transaction_effect(Dialect::MySql, sql)
    }

    /// The rows of `true` are what the server can have kept.
    #[test]
    fn what_a_broken_script_can_have_kept() {
        use DriverKind::{MariaDb, Postgres};
        for (script, my, my_open, pg, pg_open) in [
            ("INSERT INTO t VALUES (1)", true, false, true, false),
            (
                "UPDATE t SET a = 1; DELETE FROM t",
                true,
                false,
                true,
                false,
            ),
            ("SELECT 1", false, false, false, false),
            ("SELECT * FROM t FOR UPDATE", false, false, false, false),
            ("SELECT mine(1)", true, false, true, false),
            ("SHOW TABLES", false, false, false, false),
            ("CALL p()", true, true, true, false),
            ("SELECT 1; call p()", true, true, true, false),
            ("COMMIT", true, true, true, true),
            ("UPDATE t SET a = 1; COMMIT", true, true, true, true),
            ("ROLLBACK", false, false, false, false),
            ("ROLLBACK; UPDATE t SET a = 1", true, true, true, true),
            (
                "SAVEPOINT a; UPDATE t SET a = 1; ROLLBACK TO a",
                true,
                false,
                true,
                false,
            ),
            ("BEGIN; UPDATE t SET a = 1", false, true, false, false),
            ("CREATE TABLE t (a int)", true, true, true, false),
            ("SET @a = 1", false, false, false, false),
            ("SET autocommit = 1", false, true, false, false),
        ] {
            let kept = [
                may_have_committed(MariaDb, script, false),
                may_have_committed(MariaDb, script, true),
                may_have_committed(Postgres, script, false),
                may_have_committed(Postgres, script, true),
            ];
            assert_eq!(kept, [my, my_open, pg, pg_open], "{script}");
        }
        for script in [
            "/*! CALL p() */",
            "UPDATE t SET a = 1 /*! , b = 2 */",
            "SET PASSWORD = 'x'",
            "SET STATEMENT max_statement_time = 5 FOR CALL p()",
            "SET @a = 1, autocommit = 1",
            "BEGIN NOT ATOMIC COMMIT; END",
            "IF 1 THEN CALL p(); END IF",
            "EXECUTE IMMEDIATE 'COMMIT'",
            "FLUSH TABLES",
            "LOAD INDEX INTO CACHE t",
            "INSTALL PLUGIN a SONAME 'b'",
        ] {
            assert!(may_have_committed(MariaDb, script, true), "{script}");
        }
        for script in [
            "(SELECT 1) UNION (SELECT 2)",
            "LOAD DATA INFILE 'a' INTO TABLE t",
            "CREATE TEMPORARY TABLE t (a int)",
            "WITH a AS (SELECT 1) SELECT * FROM a",
            "DO sleep(1)",
        ] {
            assert!(!may_have_committed(MariaDb, script, true), "{script}");
        }
        for script in ["VACUUM t", "CREATE DATABASE a"] {
            assert!(may_have_committed(Postgres, script, false), "{script}");
            assert!(!may_have_committed(Postgres, script, true), "{script}");
        }
    }

    #[test]
    fn only_one_known_statement_cannot_commit() {
        for dialect in [Dialect::MySql, Dialect::Postgres] {
            for sql in [
                "UPDATE t SET a = 1;",
                "/* a */ insert into t values (1)",
                "WITH x AS (SELECT 1) DELETE FROM t",
            ] {
                assert!(cannot_commit(dialect, sql), "{sql}");
            }
            for sql in [
                "CALL p()",
                "DO $$ BEGIN COMMIT; END $$",
                "EXECUTE s",
                "SET autocommit = 1",
                "CREATE TABLE t (a int)",
                "UPDATE t SET a = 1; COMMIT",
                "BEGIN NOT ATOMIC COMMIT; END",
                "/*! COMMIT */",
                "",
            ] {
                assert!(!cannot_commit(dialect, sql), "{sql}");
            }
        }
    }

    #[test]
    fn transaction_settings_are_recognised() {
        for s in [
            "SET TRANSACTION ISOLATION LEVEL SERIALIZABLE",
            "SET SESSION TRANSACTION READ WRITE",
            "set autocommit = 0",
            "SET @@autocommit = 0",
            "SET @@session.autocommit = 1",
            "SET SESSION autocommit = 0",
        ] {
            assert!(configures_transactions(s), "{s}");
        }
        for s in [
            "SET @x = 1",
            "SET NAMES utf8mb4",
            "SELECT 'SET autocommit'",
            "UPDATE t SET autocommit = 0",
        ] {
            assert!(!configures_transactions(s), "{s}");
        }
    }

    #[test]
    fn transaction_statements_are_recognised() {
        use TxEffect::*;
        for (sql, effect) in [
            ("BEGIN", Begin),
            ("begin work", Begin),
            ("START TRANSACTION", Begin),
            ("start transaction read only", Begin),
            ("COMMIT", Commit),
            ("commit work", Commit),
            ("ROLLBACK", Rollback),
            ("ROLLBACK TO SAVEPOINT a", None),
            ("SAVEPOINT a", None),
            ("BEGIN NOT ATOMIC SELECT 1; END", None),
            ("ALTER TABLE t ADD c INT", ImplicitCommit),
            ("create table t (id int)", ImplicitCommit),
            ("CREATE TEMPORARY TABLE t (id INT)", None),
            ("DROP TABLE t", ImplicitCommit),
            ("DROP TEMPORARY TABLE t", None),
            ("TRUNCATE TABLE t", ImplicitCommit),
            ("RENAME TABLE a TO b", ImplicitCommit),
            ("GRANT SELECT ON *.* TO u", ImplicitCommit),
            ("LOCK TABLES t WRITE", ImplicitCommit),
            ("UPDATE t SET a = 1", None),
            ("SELECT 'COMMIT'", None),
        ] {
            assert_eq!(transaction_effect(sql), effect, "{sql:?}");
        }
    }
}

#[cfg(test)]
mod postgres_tests {
    use super::*;
    use crate::domain::sql::changes_data;
    use Dialect::Postgres;

    #[test]
    fn transaction_table() {
        use TxEffect::*;
        for (sql, effect) in [
            ("BEGIN", Begin),
            ("begin isolation level serializable", Begin),
            ("START TRANSACTION", Begin),
            ("COMMIT", Commit),
            ("commit and chain", Commit),
            ("END", Commit),
            ("PREPARE TRANSACTION 'x'", Commit),
            ("PREPARE TRANSACTION $$x$$", Commit),
            ("PREPARE p AS SELECT 1", None),
            ("PREPARE transaction AS SELECT 1", None),
            ("PREPARE transaction (int) AS SELECT $1", None),
            ("ROLLBACK", Rollback),
            ("ABORT", Rollback),
            ("ROLLBACK TO a", None),
            ("ROLLBACK WORK TO SAVEPOINT a", None),
            ("SAVEPOINT a", None),
            ("COMMIT PREPARED 'x'", Standalone),
            ("ROLLBACK PREPARED 'x'", Standalone),
            ("VACUUM", Standalone),
            ("VACUUM (FULL) t", Standalone),
            ("ALTER SYSTEM SET work_mem = '1MB'", Standalone),
            ("CREATE DATABASE d", Standalone),
            ("DROP DATABASE d", Standalone),
            ("CREATE TABLESPACE s LOCATION '/x'", Standalone),
            ("DROP TABLESPACE s", Standalone),
            ("CREATE INDEX CONCURRENTLY i ON t (a)", Standalone),
            ("CREATE UNIQUE INDEX CONCURRENTLY i ON t (a)", Standalone),
            ("DROP INDEX CONCURRENTLY i", Standalone),
            ("REINDEX TABLE CONCURRENTLY t", Standalone),
            ("REINDEX (CONCURRENTLY) TABLE t", Standalone),
            ("REINDEX (VERBOSE, CONCURRENTLY on) TABLE t", Standalone),
            ("REINDEX (CONCURRENTLY false) TABLE t", None),
            ("REINDEX (CONCURRENTLY 'OFF', VERBOSE) TABLE t", None),
            ("REINDEX (CONCURRENTLY \"off\") TABLE t", None),
            ("REINDEX (CONCURRENTLY 0) TABLE t", None),
            // The last one counts.
            ("REINDEX (CONCURRENTLY, CONCURRENTLY false) TABLE t", None),
            (
                "REINDEX (CONCURRENTLY false, CONCURRENTLY) TABLE t",
                Standalone,
            ),
            ("REINDEX (CONCURRENTLY false) SCHEMA s", Standalone),
            ("REINDEX DATABASE d", Standalone),
            ("REINDEX (VERBOSE) SYSTEM d", Standalone),
            ("REINDEX SCHEMA s", Standalone),
            ("DISCARD ALL", Standalone),
            ("CLUSTER", Standalone),
            ("CLUSTER VERBOSE", Standalone),
            ("CLUSTER (VERBOSE)", Standalone),
            ("ALTER DATABASE \"d\" SET TABLESPACE s", Standalone),
            (
                "ALTER TABLE ONLY t DETACH PARTITION \"p\" CONCURRENTLY",
                Standalone,
            ),
            ("CLUSTER t USING i", None),
            ("CLUSTER (VERBOSE) \"t\"", None),
            ("ALTER DATABASE d SET work_mem = 100", None),
            ("ALTER TABLE t DETACH PARTITION p", None),
            ("ALTER TABLE t DETACH PARTITION p FINALIZE", None),
            ("DISCARD PLANS", None),
            ("REINDEX TABLE t", None),
            ("REINDEX TABLE \"concurrently\"", None),
            ("CREATE INDEX i ON t (a)", None),
            ("CREATE INDEX \"concurrently\" ON t (a)", None),
            ("DROP INDEX i", None),
            ("CREATE TABLE t (id int)", None),
            ("ALTER TABLE t ADD c int", None),
            ("DROP TABLE t", None),
            ("TRUNCATE t", None),
            ("GRANT SELECT ON t TO u", None),
            ("LOCK TABLE t", None),
            ("ANALYZE t", None),
            ("UPDATE t SET a = 1", None),
            ("SELECT 'COMMIT'", None),
        ] {
            assert_eq!(transaction_effect(Postgres, sql), effect, "{sql:?}");
        }
    }

    #[test]
    fn ddl_changes_what_a_transaction_can_roll_back() {
        for sql in [
            "INSERT INTO t VALUES (1)",
            "UPDATE t SET a = 1",
            "DELETE FROM t",
            "CALL p()",
            "EXECUTE p",
            "MERGE INTO t USING u ON true WHEN MATCHED THEN DELETE",
            "TRUNCATE t",
            "COPY t FROM '/tmp/x'",
            "DO $$ BEGIN END $$",
            "CREATE TABLE t (id int)",
            "ALTER TABLE t ADD c int",
            "drop table t",
            "GRANT SELECT ON t TO u",
            "REVOKE SELECT ON t FROM u",
            "COMMENT ON TABLE t IS 'x'",
            "REFRESH MATERIALIZED VIEW v",
            "REINDEX TABLE t",
            "IMPORT FOREIGN SCHEMA s FROM SERVER x INTO y",
            "REASSIGN OWNED BY a TO b",
            "SECURITY LABEL ON TABLE t IS 'x'",
            "WITH d AS (DELETE FROM t RETURNING *) SELECT * FROM d",
            "SELECT * INTO n FROM t",
            "(SELECT nextval('s')) UNION SELECT 1",
        ] {
            assert!(changes_data(Postgres, sql), "{sql:?}");
        }
        for sql in [
            "SELECT 1",
            "SET a = 1",
            "BEGIN",
            "LISTEN x",
            "VACUUM t",
            "CREATE DATABASE d",
            "DROP INDEX CONCURRENTLY i",
            "REINDEX SCHEMA s",
            "ALTER SYSTEM RESET ALL",
            "",
        ] {
            assert!(!changes_data(Postgres, sql), "{sql:?}");
        }
    }

    #[test]
    fn transaction_settings_are_recognised() {
        for sql in [
            "SET SESSION CHARACTERISTICS AS TRANSACTION READ WRITE",
            "set default_transaction_isolation = 'serializable'",
            "SET SESSION default_transaction_read_only TO off",
            "SET \"default_transaction_read_only\" = off",
        ] {
            assert!(configures_transactions(Postgres, sql), "{sql:?}");
        }
        for sql in [
            "SET autocommit = 0",
            // These only work inside a transaction.
            "SET TRANSACTION ISOLATION LEVEL SERIALIZABLE",
            "SET LOCAL TRANSACTION READ ONLY",
            "SET search_path = 'transaction'",
            "SELECT 1 AS transaction",
        ] {
            assert!(!configures_transactions(Postgres, sql), "{sql:?}");
        }
    }
}
