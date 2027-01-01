//! What can be cut off after some rows, or asked again.

use super::{Dialect, DriverKind, TokenKind, is_write, split_statements, tokenize};
use crate::domain::calls::calls_only_known;

/// Whether the server may stop after the rows that are shown: `statement` is a
/// query that does nothing else that counts. Not when that would lock fewer
/// rows, write a file that is not whole, or have a function called less often
/// that could do anything.
pub fn can_limit_rows(server: DriverKind, statement: &str) -> bool {
    let first = tokenize(server.dialect(), statement)
        .into_iter()
        .find(|t| !matches!(t.kind, TokenKind::Whitespace | TokenKind::Comment));
    let selects = first.is_some_and(|t| {
        ["SELECT", "WITH", "TABLE", "VALUES", "("]
            .iter()
            .any(|w| statement[t.range.clone()].eq_ignore_ascii_case(w))
    });
    selects
        && !is_write(server.dialect(), statement)
        && !locks_or_keeps(server.dialect(), statement)
        && calls_only_known(server, statement)
}

/// Whether a query locks its rows or puts them somewhere: `FOR UPDATE`, `FOR NO
/// KEY UPDATE`, `LOCK IN SHARE MODE`, `INTO @a`. `SQL_CALC_FOUND_ROWS` counts
/// them for the next one.
fn locks_or_keeps(dialect: Dialect, statement: &str) -> bool {
    let words: Vec<String> = tokenize(dialect, statement)
        .into_iter()
        .filter(|t| matches!(t.kind, TokenKind::Keyword | TokenKind::Word))
        .map(|t| statement[t.range].to_ascii_uppercase())
        .collect();
    let locks = words.windows(2).any(|w| {
        matches!(
            (w[0].as_str(), w[1].as_str()),
            ("FOR", "UPDATE" | "SHARE" | "NO" | "KEY") | ("LOCK", "IN")
        )
    });
    let keeps = |w: &String| w == "INTO" || w == "SQL_CALC_FOUND_ROWS";
    locks || words.iter().any(keeps)
}

/// Whether `sql` is one query that can simply be asked again, for more of its
/// rows: it reads, and does nothing else that counts.
pub fn can_read_again(server: DriverKind, sql: &str) -> bool {
    matches!(
        &split_statements(server.dialect(), sql)[..],
        [range] if can_limit_rows(server, &sql[range.clone()])
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_are_limited_only_where_that_changes_nothing_else() {
        for server in DriverKind::ALL {
            let can = |sql| super::can_limit_rows(server, sql);
            assert!(can("SELECT * FROM t"));
            assert!(can("-- all\n(SELECT 1) UNION (SELECT 2)"));
            assert!(can("WITH q AS (SELECT 1) SELECT * FROM q -- FOR UPDATE"));
            assert!(can(
                "SELECT 'for update', substring(a for 2) FROM t LIMIT 9"
            ));
            assert!(!can("SELECT * FROM t FOR UPDATE"));
            assert!(!can("select * from (select * from t for share) x"));
            assert!(!can("SELECT mine(a) FROM t"));
            assert!(!can("EXPLAIN SELECT 1") && !can("SHOW x") && !can(""));
            assert!(!can("DELETE FROM t RETURNING *") && !can("CALL p()"));

            let again = |sql| super::can_read_again(server, sql);
            assert!(again("-- all\nselect * from t limit 9;"));
            assert!(again("WITH q AS (SELECT 1) SELECT * FROM q"));
            assert!(!again("SELECT 1; SELECT 2") && !again(""));
            assert!(!again("DELETE FROM t RETURNING *") && !again("SHOW x"));
            assert!(!again("SELECT * FROM t FOR UPDATE") && !again("CALL p()"));
            assert!(!again("SELECT mine(a) FROM t"));
        }
        for server in [DriverKind::MySql, DriverKind::MariaDb] {
            let can = |sql| super::can_limit_rows(server, sql);
            assert!(!can("SELECT * FROM t LOCK IN SHARE MODE"));
            assert!(!can("SELECT * FROM t INTO OUTFILE '/tmp/t'"));
            assert!(!can("SELECT a FROM t INTO @a"));
            assert!(!can("SELECT * FROM t /*!50000 FOR UPDATE */"));
            assert!(!can("SELECT SQL_CALC_FOUND_ROWS * FROM t"));
            assert!(!can("SELECT FOUND_ROWS()") && !can("EXECUTE s"));
        }
        let postgres = |sql| super::can_limit_rows(DriverKind::Postgres, sql);
        assert!(postgres("TABLE t") && postgres("VALUES (1), (2)"));
        assert!(!postgres("SELECT * FROM t FOR NO KEY UPDATE"));
        assert!(!postgres("SELECT * INTO u FROM t"));
        assert!(!postgres("SELECT nextval('s') FROM t"));
        assert!(!postgres(
            "WITH d AS (DELETE FROM t RETURNING *) SELECT * FROM d"
        ));
        assert!(!postgres("SHOW ALL"));
    }
}
