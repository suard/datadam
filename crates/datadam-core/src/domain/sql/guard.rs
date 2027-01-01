//! What the mode of a connection asks about or refuses.

use super::parts::{Part, by_parenthesis, group, parts, top_level_words};
use super::{Dialect, TokenKind, tokenize};

/// Statement kinds that only read. A statement counts as reading only when it
/// starts with one of these and contains nothing that writes (see `is_write`).
pub(super) const READ_STARTS: &[&str] = &[
    "DESC", "DESCRIBE", "EXPLAIN", "HELP", "SELECT", "SHOW", "TABLE", "USE", "VALUES", "WITH",
];

/// Whether a single statement may change data, settings or the session.
///
/// Fail safe: anything that is not clearly a read counts as a write, including
/// `SET` (it could turn a read-only session back to read-write), transactions,
/// `CALL`, `DO` and unknown statements. A read statement still counts as a
/// write when it contains `INSERT`/`REPLACE` (not as a function call),
/// `UPDATE` (except `FOR UPDATE`), `DELETE`, `OUTFILE` or `DUMPFILE`, or a
/// MySQL executable comment (`/*! ... */`). Strings and normal comments are
/// ignored.
///
/// PostgreSQL has other read statements, writes with `MERGE` and `SELECT …
/// INTO` too, and has functions that change the session or the server.
/// A function of the user's own is not seen through; in a read-only session
/// the server refuses what it does to tables.
pub fn is_write(dialect: Dialect, statement: &str) -> bool {
    match dialect {
        Dialect::MySql => is_write_mysql(statement),
        Dialect::Postgres => is_write_postgres(statement),
    }
}

pub(super) fn is_write_mysql(statement: &str) -> bool {
    let mut words: Vec<String> = Vec::new();
    for tok in tokenize(Dialect::MySql, statement) {
        let text = &statement[tok.range.clone()];
        match tok.kind {
            TokenKind::Whitespace | TokenKind::String | TokenKind::QuotedIdent => {}
            TokenKind::Comment => {
                if text.starts_with("/*!") || text.starts_with("/*M!") {
                    return true;
                }
            }
            TokenKind::Keyword | TokenKind::Word => words.push(text.to_ascii_uppercase()),
            _ => words.push(text.to_string()),
        }
    }
    let Some(first) = words.first() else {
        return false;
    };
    if first != "(" && !READ_STARTS.contains(&first.as_str()) {
        return true;
    }
    words.iter().enumerate().any(|(i, w)| match w.as_str() {
        "DELETE" | "OUTFILE" | "DUMPFILE" => true,
        "INSERT" | "REPLACE" => words.get(i + 1).map(String::as_str) != Some("("),
        "UPDATE" => i == 0 || words[i - 1] != "FOR",
        _ => false,
    })
}

/// As [`READ_STARTS`], for PostgreSQL. A `(` reads as well.
pub(super) const POSTGRES_READ_STARTS: &[&str] = &[
    "SELECT", "WITH", "VALUES", "TABLE", "SHOW", "EXPLAIN", "FETCH",
];

/// Functions that make a `SELECT` a write: they change settings (and could
/// switch off read-only), sequences, other sessions or the server.
const POSTGRES_WRITING_FUNCTIONS: &[&str] = &[
    "set_config",
    "nextval",
    "setval",
    "pg_terminate_backend",
    "pg_cancel_backend",
    "pg_reload_conf",
    "pg_create_physical_replication_slot",
    "pg_create_logical_replication_slot",
    "pg_drop_replication_slot",
    "pg_switch_wal",
    "pg_create_restore_point",
    "pg_logical_emit_message",
    "pg_stat_reset",
];

fn is_write_postgres(statement: &str) -> bool {
    let parts = parts(statement);
    if parts.is_empty() {
        return false;
    }
    let parts = match explained(&parts) {
        Some(explain) => explain.statement,
        None => &parts,
    };
    let reads = parts
        .first()
        .is_some_and(|p| p.is("(") || p.is_any(POSTGRES_READ_STARTS));
    !reads
        || (0..parts.len()).any(|i| {
            let next_is = |word| parts.get(i + 1).is_some_and(|p| p.is(word));
            let after = |words: &[&str]| {
                i >= words.len()
                    && words
                        .iter()
                        .zip(&parts[i - words.len()..])
                        .all(|(word, p)| p.is(word))
            };
            let part = &parts[i];
            part.is_any(&["DELETE", "MERGE", "INTO"])
                || part.is("INSERT") && !next_is("(")
                || part.is("UPDATE") && !after(&["FOR"]) && !after(&["FOR", "NO", "KEY"])
                || next_is("(") && POSTGRES_WRITING_FUNCTIONS.iter().any(|f| part.names(f))
                // `U&"…"` can spell any name with escapes, and `UESCAPE` may
                // stand between it and the `(`.
                || part.kind == TokenKind::QuotedIdent
                    && after(&["U", "&"])
                    && (next_is("(") || next_is("UESCAPE"))
        })
}

/// An `EXPLAIN` taken apart.
struct Explain<'p, 'a> {
    /// It has `ANALYZE`, so the server runs the statement.
    analyze: bool,
    statement: &'p [Part<'a>],
}

fn explained<'p, 'a>(parts: &'p [Part<'a>]) -> Option<Explain<'p, 'a>> {
    const ANALYZE: [&str; 2] = ["analyze", "analyse"];
    if !parts.first()?.is("EXPLAIN") {
        return None;
    }
    // `EXPLAIN (SELECT 1)` has no options but a statement in parentheses.
    let has_options = parts.get(1).is_some_and(|p| p.is("("))
        && !parts
            .get(2)
            .is_some_and(|p| p.is_any(&["SELECT", "WITH", "VALUES", "TABLE", "("]));
    let (options, statement) = if has_options {
        let options = group(parts, 1);
        (options, parts.get(options.len() + 3..).unwrap_or_default())
    } else {
        let end = parts[1..]
            .iter()
            .position(|p| !p.is_any(&ANALYZE) && !p.is("VERBOSE"))
            .map_or(parts.len(), |n| n + 1);
        (&parts[1..end], &parts[end..])
    };
    Some(Explain {
        // `U&"…"` can spell any option with escapes.
        analyze: options.iter().any(|p| ANALYZE.iter().any(|a| p.names(a)))
            || options
                .windows(2)
                .any(|w| w[0].is("&") && w[1].kind == TokenKind::QuotedIdent),
        statement,
    })
}

/// Whether a statement is an `UPDATE` or `DELETE` without a `WHERE` of its own, so
/// it changes or removes every row of its table. A `WHERE` inside parentheses (a
/// subquery), a string, a quoted identifier or a comment does not count. `LIMIT`
/// alone does not make a statement bounded.
///
/// In PostgreSQL a CTE can write as well, so every parenthesised `UPDATE` or
/// `DELETE` needs a `WHERE` too. `EXPLAIN ANALYZE` runs what it explains; a
/// plain `EXPLAIN` runs nothing and never is one.
pub fn is_unbounded_write(dialect: Dialect, statement: &str) -> bool {
    match dialect {
        Dialect::MySql => is_unbounded_write_mysql(statement),
        Dialect::Postgres => is_unbounded_write_postgres(statement),
    }
}

fn is_unbounded_write_postgres(statement: &str) -> bool {
    let parts = parts(statement);
    let parts = match explained(&parts) {
        Some(explain) if explain.analyze => explain.statement,
        // Nothing runs.
        Some(_) => return false,
        None => &parts,
    };
    by_parenthesis(parts).iter().any(|own| lacks_where(own))
}

/// Whether these parts, all of one depth, are an `UPDATE` or `DELETE`, perhaps
/// after a `WITH`, without a `WHERE`.
fn lacks_where(own: &[&Part<'_>]) -> bool {
    let Some(first) = own.first() else {
        return false;
    };
    if !first.is_any(&["UPDATE", "DELETE", "WITH"]) {
        return false;
    }
    let last_set = own.iter().rposition(|p| p.is("SET"));
    // `insert`, `update` and `delete` can also name a CTE or a column, so a
    // verb only counts with what has to follow it.
    let verb = own.iter().enumerate().find(|(i, p)| {
        let next = own.get(i + 1);
        let next_is = |word| next.is_some_and(|n| n.is(word));
        p.is("SELECT")
            || p.is_any(&["INSERT", "MERGE"]) && next_is("INTO")
            || p.is("DELETE") && next_is("FROM")
            || p.is("UPDATE")
                && !next_is("AS")
                && next.is_some_and(|n| n.is_word() || n.kind == TokenKind::QuotedIdent)
                && last_set.is_some_and(|last| last > *i)
    });
    // After `AS` or a dot, `where` is a name.
    let has_where = own
        .windows(2)
        .any(|w| w[1].is("WHERE") && !w[0].is_any(&["AS", "."]));
    verb.is_some_and(|(_, p)| p.is_any(&["UPDATE", "DELETE"])) && !has_where
}

fn is_unbounded_write_mysql(statement: &str) -> bool {
    let words = top_level_words(Dialect::MySql, statement);
    let kind = match words.first().map(String::as_str) {
        // After a CTE the statement itself starts with its first verb.
        Some("WITH") => words
            .iter()
            .map(String::as_str)
            .find(|w| matches!(*w, "SELECT" | "INSERT" | "REPLACE" | "UPDATE" | "DELETE")),
        first => first,
    };
    matches!(kind, Some("UPDATE" | "DELETE")) && !words.iter().any(|w| w == "WHERE")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::sql::testing::{ends_in_time, split_statements};

    fn is_write(sql: &str) -> bool {
        super::is_write(Dialect::MySql, sql)
    }

    fn write_statements(sql: &str) -> Vec<&str> {
        let all = split_statements(sql).into_iter().map(|r| &sql[r]);
        all.filter(|s| is_write(s)).collect()
    }

    fn unbounded_writes(sql: &str) -> Vec<&str> {
        let all = split_statements(sql).into_iter().map(|r| &sql[r]);
        all.filter(|s| is_unbounded_write(Dialect::MySql, s))
            .collect()
    }

    #[test]
    fn a_long_statement_is_read_once_for_a_where() {
        for start in ["(", "(WITH a AS ", "(UPDATE t "] {
            let statement = format!("SELECT {}", start.repeat(200_000));
            ends_in_time(start, move || {
                is_unbounded_write(Dialect::Postgres, &statement)
            });
        }
        let updates = "UPDATE t ".repeat(200_000);
        assert!(!ends_in_time("UPDATE", move || {
            is_unbounded_write(Dialect::Postgres, &updates)
        }));
    }

    #[test]
    fn reads_are_not_writes() {
        for sql in [
            "SELECT * FROM t WHERE name = 'DELETE me'",
            "select id from t for update",
            "SELECT REPLACE(name, 'a', 'b'), INSERT(name, 1, 2, 'x') FROM t",
            "  -- delete everything?\n SHOW TABLES",
            "DESCRIBE t",
            "desc t",
            "EXPLAIN SELECT 1",
            "WITH x AS (SELECT 1) SELECT * FROM x",
            "(SELECT 1) UNION (SELECT 2)",
            "USE shop",
            "SELECT `delete` FROM t /* update */",
            "",
        ] {
            assert!(!is_write(sql), "{sql:?} must count as a read");
        }
    }

    #[test]
    fn writes_and_unknowns_are_writes() {
        for sql in [
            "UPDATE t SET a = 1",
            "insert into t values (1)",
            "REPLACE INTO t VALUES (1)",
            "DELETE FROM t",
            "DROP TABLE t",
            "TRUNCATE t",
            "ALTER TABLE t ADD c INT",
            "SET SESSION TRANSACTION READ WRITE",
            "START TRANSACTION READ WRITE",
            "CALL p()",
            "GRANT ALL ON *.* TO x",
            "SELECT * FROM t INTO OUTFILE '/tmp/x'",
            "SELECT 1 INTO DUMPFILE '/tmp/x'",
            "EXPLAIN DELETE FROM t",
            "WITH x AS (SELECT 1) UPDATE t SET a = 1",
            "SELECT 1 /*! , (DELETE FROM t) */",
            "ANALYZE SELECT 1",
            "frobnicate",
        ] {
            assert!(is_write(sql), "{sql:?} must count as a write");
        }
    }

    #[test]
    fn finds_the_writing_statements_in_a_script() {
        let sql = "SELECT 1; UPDATE t SET a = ';'; SHOW TABLES; DELETE FROM t";
        assert_eq!(
            write_statements(sql),
            vec!["UPDATE t SET a = ';'", "DELETE FROM t"]
        );
    }

    #[test]
    fn unbounded_writes_are_found() {
        for s in [
            "UPDATE t SET a = 1",
            "delete from t",
            "  /* x */ delete\nFROM t",
            "DELETE FROM t LIMIT 10",
            "DELETE FROM t ORDER BY id LIMIT 10",
            "UPDATE t SET a = (SELECT b FROM u WHERE id = 1)",
            "UPDATE t SET a = 'where'",
            "UPDATE t SET a = 1 -- WHERE id = 1",
            "UPDATE t SET `where` = 1",
            "DELETE t1 FROM t1 JOIN t2 ON t1.id = t2.id",
            "WITH x AS (SELECT 1) DELETE FROM t",
        ] {
            // The same slice the statement splitter gives (comments around
            // a statement are not part of it).
            let expected = write_statements(s);
            assert_eq!(expected.len(), 1, "{s:?}");
            assert_eq!(unbounded_writes(s), expected, "{s:?}");
        }
    }

    #[test]
    fn bounded_and_other_statements_are_not() {
        for s in [
            "UPDATE t SET a = 1 WHERE id = 1",
            "DELETE FROM t WHERE id = 1",
            "UPDATE t1 JOIN t2 ON t1.id = t2.id SET t1.a = 1 WHERE t2.b = 2",
            "WITH x AS (SELECT 1) DELETE FROM t WHERE id IN (SELECT * FROM x)",
            "INSERT INTO t VALUES (1) ON DUPLICATE KEY UPDATE a = 1",
            "REPLACE INTO t VALUES (1)",
            "SELECT * FROM t FOR UPDATE",
            "SELECT * FROM t",
            "",
        ] {
            assert!(unbounded_writes(s).is_empty(), "{s:?}");
        }
    }

    #[test]
    fn only_the_unbounded_statements_of_a_script() {
        let script = "UPDATE t SET a = 1 WHERE id = 1; DELETE FROM u; SELECT 1; UPDATE v SET b = 2";
        assert_eq!(
            unbounded_writes(script),
            vec!["DELETE FROM u", "UPDATE v SET b = 2"]
        );
    }
}

#[cfg(test)]
mod postgres_tests {
    use super::*;
    use crate::domain::sql::testing::postgres::statements;
    use Dialect::Postgres;

    /// What the guards say about each statement of `sql`: (write, no WHERE).
    fn verdicts(sql: &str) -> Vec<(bool, bool)> {
        statements(sql)
            .iter()
            .map(|s| (is_write(Postgres, s), is_unbounded_write(Postgres, s)))
            .collect()
    }

    const READ: (bool, bool) = (false, false);

    const WRITE: (bool, bool) = (true, false);

    const UNBOUNDED: (bool, bool) = (true, true);

    /// The guard table of the specification, row by row.
    #[test]
    fn guard_table() {
        for (sql, expected) in [
            ("SELECT $$ ; DELETE FROM t $$", &[READ][..]),
            ("SELECT $a$ $$ ; $a$; DELETE FROM t", &[READ, UNBOUNDED]),
            (r"SELECT 'a\'; DELETE FROM t; --'", &[READ, UNBOUNDED]),
            (r"SELECT E'a\'; DELETE FROM t; --'", &[READ]),
            ("SELECT E'a'\n'b\\'; DELETE FROM t; --'", &[READ]),
            ("SELECT 1 /* /* */ ; DELETE FROM t */", &[READ]),
            ("DELETE FROM t --WHERE id = 1", &[UNBOUNDED]),
            ("DELETE FROM t # WHERE id = 1", &[WRITE]),
            (
                "WITH d AS (DELETE FROM t RETURNING *) SELECT * FROM d",
                &[UNBOUNDED],
            ),
            (
                "WITH d AS (DELETE FROM t WHERE id=1 RETURNING *) SELECT * FROM d",
                &[WRITE],
            ),
            (
                "WITH d AS (DELETE FROM t RETURNING *) INSERT INTO a SELECT * FROM d WHERE x",
                &[UNBOUNDED],
            ),
            ("SELECT * INTO n FROM t", &[WRITE]),
            ("EXPLAIN ANALYZE DELETE FROM t", &[UNBOUNDED]),
            ("EXPLAIN (ANALYZE, BUFFERS) UPDATE t SET a=1", &[UNBOUNDED]),
            ("EXPLAIN DELETE FROM t", &[WRITE]),
            ("EXPLAIN ANALYZE SELECT 1", &[READ]),
            ("EXPLAIN ANALYZE CREATE TABLE n AS SELECT 1", &[WRITE]),
            ("SELECT * FROM t FOR UPDATE", &[READ]),
            ("SELECT * FROM t FOR NO KEY UPDATE", &[READ]),
            (
                r#"SELECT "set_config"('default_transaction_read_only','off',false)"#,
                &[WRITE],
            ),
            (
                "INSERT INTO t VALUES (1) ON CONFLICT (id) DO UPDATE SET a = 1",
                &[WRITE],
            ),
            ("UPDATE t SET a = u.b FROM u", &[UNBOUNDED]),
            ("DO $$ BEGIN DELETE FROM t; END $$", &[WRITE]),
            ("SELECT my_writing_function()", &[READ]),
            ("SELECT 1 AS delete", &[WRITE]),
        ] {
            assert_eq!(verdicts(sql), expected, "{sql:?}");
        }
    }

    #[test]
    fn reads_are_known_by_their_start() {
        for sql in [
            "select 1",
            "WITH x AS (SELECT 1) SELECT * FROM x",
            "VALUES (1), (2)",
            "TABLE t",
            "SHOW search_path",
            "EXPLAIN SELECT 1",
            "EXPLAIN VERBOSE SELECT 1",
            "EXPLAIN (ANALYZE, FORMAT json) SELECT 1",
            "EXPLAIN (SELECT 1)",
            "FETCH 10 FROM c",
            "(SELECT 1) UNION (SELECT 2)",
            "SELECT \"delete\", 'update', insert(a) FROM t -- merge",
            "SELECT set_config, nextval FROM t",
            "",
        ] {
            assert!(!is_write(Postgres, sql), "{sql:?}");
        }
        for sql in [
            // Reads in MySQL, not here.
            "DESCRIBE t",
            "HELP x",
            "USE x",
            "SET a = 1",
            "CALL p()",
            "MERGE INTO t USING u ON true WHEN MATCHED THEN DELETE",
            "COPY t TO '/tmp/x'",
            "BEGIN",
            "VACUUM",
            "'x' SELECT",
            "frobnicate",
        ] {
            assert!(is_write(Postgres, sql), "{sql:?}");
        }
    }

    #[test]
    fn a_read_start_may_still_write() {
        for sql in [
            "WITH x AS (SELECT 1) INSERT INTO t SELECT * FROM x",
            "WITH m AS (MERGE INTO t USING u ON true WHEN MATCHED THEN DO NOTHING RETURNING *) TABLE m",
            "SELECT 1INTO n",
            "WITH u AS (UPDATE t SET a = 1 WHERE b RETURNING *) SELECT * FROM u FOR UPDATE",
            "SELECT nextval('s')",
            "SELECT pg_catalog . SETVAL /* x */ ('s', 1)",
            "SELECT * FROM pg_terminate_backend(1)",
            "SELECT pg_cancel_backend(1)",
            "SELECT pg_reload_conf()",
            "EXPLAIN ANALYZE SELECT set_config('a.b', 'c', false)",
            // Spells set_config with an escape the guard does not decode.
            r#"SELECT U&"\0073et_config"('a.b', 'c', false)"#,
            r#"SELECT U&"!0073et_config" UESCAPE '!' ('a.b', 'c', false)"#,
            r#"SELECT U&"set!005fconfig" uescape '!' ('a.b', 'c', false)"#,
            r#"SELECT U&"set_config" UESCAPE '!' ('a.b', 'c', false)"#,
            r#"SELECT pg_catalog.U&"!0073et_config" /**/ UESCAPE '!' ('a.b', 'c', false)"#,
            "SELECT pg_create_physical_replication_slot('s')",
            "SELECT pg_create_logical_replication_slot('s', 'pgoutput')",
            "SELECT pg_drop_replication_slot('s')",
            "SELECT pg_switch_wal()",
            "SELECT pg_create_restore_point('p')",
            "SELECT pg_logical_emit_message(false, 'a', 'b')",
            "SELECT \"pg_stat_reset\"()",
            "EXPLAIN (VERBOSE) CREATE TABLE n AS SELECT 1",
            "EXPLAIN ANALYSE EXECUTE p",
        ] {
            assert!(is_write(Postgres, sql), "{sql:?}");
        }
    }

    #[test]
    fn every_way_to_miss_the_where_is_found() {
        for sql in [
            "WITH x AS (SELECT 1) DELETE FROM t",
            "WITH x AS (SELECT 1 WHERE true) UPDATE t SET a = 1",
            "WITH x AS MATERIALIZED (UPDATE ONLY \"t\" SET a = 1 RETURNING *) TABLE x",
            // Names that look like a verb or a WHERE.
            "WITH insert AS (SELECT 1) DELETE FROM t",
            "WITH insert (a) AS (SELECT 1) DELETE FROM t",
            "WITH values (a) AS (SELECT 1) UPDATE t SET a = 1",
            "DELETE FROM t RETURNING id AS where",
            "UPDATE t SET a = t.where",
            "UPDATE t SET a = (SELECT b FROM u WHERE id = 1)",
            "EXPLAIN VERBOSE ANALYZE DELETE FROM t",
            "EXPLAIN ANALYSE DELETE FROM t",
            r#"EXPLAIN ("analyze") DELETE FROM t"#,
            r#"EXPLAIN (U&"\0061nalyze") DELETE FROM t"#,
            r#"EXPLAIN (VERBOSE, U&"!0061nalyze" UESCAPE '!') DELETE FROM t"#,
            "EXPLAIN ANALYZE WITH d AS (DELETE FROM t RETURNING *) TABLE d",
            "COPY (DELETE FROM t RETURNING *) TO '/tmp/x'",
        ] {
            assert_eq!(verdicts(sql), [UNBOUNDED], "{sql:?}");
        }
    }

    #[test]
    fn bounded_writes_are_left_alone() {
        for sql in [
            "UPDATE t SET a = 1 WHERE id = 1",
            "DELETE FROM t USING u WHERE t.id = u.id",
            "WITH x AS (SELECT 1) DELETE FROM t WHERE id IN (TABLE x)",
            "EXPLAIN ANALYZE DELETE FROM t WHERE id = 1",
            "EXPLAIN (VERBOSE) DELETE FROM t",
            // Without ANALYZE nothing runs, in a CTE neither.
            "EXPLAIN WITH d AS (DELETE FROM t RETURNING *) SELECT * FROM d",
            "TRUNCATE t",
            "MERGE INTO t USING u ON true WHEN MATCHED THEN DELETE",
            // Columns called like a verb.
            "INSERT INTO rights (update, delete) VALUES (true, true)",
            "CREATE TABLE rights (delete boolean, update boolean)",
        ] {
            assert_eq!(verdicts(sql), [WRITE], "{sql:?}");
        }
    }
}
