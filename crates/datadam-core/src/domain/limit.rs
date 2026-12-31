//! Telling a MySQL server how many rows are of use, by a `LIMIT` in the
//! statement itself. The setting `sql_select_limit` would be simpler, but it
//! also holds for the queries in a stored function, which then gives another
//! answer: a function in the text can be seen, one in a view can't.
//!
//! The user knows nothing of that `LIMIT`, so an error must not show it either.

use std::ops::Range;

use super::DriverKind;
use super::sql::{
    LexState, Token, TokenKind, can_limit_rows, split_statements, tokenize, tokenize_line,
};

/// A script as it goes to the server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Limited {
    pub sql: String,
    changes: Vec<Change>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Change {
    /// The place in the script of the user; empty for a new `LIMIT`.
    was: Range<usize>,
    /// The place in what is sent.
    is: Range<usize>,
}

/// `script` with a `LIMIT` for each query in it that the server may stop after
/// `most` rows. A higher one of the user is lowered. All else stays as it is,
/// and so does a query of which it is not clear where the `LIMIT` goes.
///
/// `backslash_escapes` is off when the session has `NO_BACKSLASH_ESCAPES`: the
/// server then sees other strings than we do.
pub fn limit_rows(
    server: DriverKind,
    script: &str,
    most: usize,
    backslash_escapes: bool,
) -> Limited {
    let mut limited = Limited {
        sql: String::with_capacity(script.len() + 16),
        changes: Vec::new(),
    };
    let mut done = 0;
    if is_plain(script, backslash_escapes) {
        for range in split_statements(server.dialect(), script) {
            let Some((place, text)) = limit_of(server, &script[range.clone()], most) else {
                continue;
            };
            let was = range.start + place.start..range.start + place.end;
            limited.sql += &script[done..was.start];
            let start = limited.sql.len();
            limited.sql += &text;
            done = was.end;
            limited.changes.push(Change {
                was,
                is: start..limited.sql.len(),
            });
        }
    }
    limited.sql += &script[done..];
    limited
}

/// Whether a script is what it seems, and holds no code to store or to run as
/// a block: a query in there is not one of the script.
fn is_plain(script: &str, backslash_escapes: bool) -> bool {
    const SQL: super::Dialect = super::Dialect::MySql;
    if tokenize_line(SQL, script, LexState::Normal).1 != LexState::Normal {
        return false;
    }
    let mut changes_strings = !backslash_escapes;
    for token in tokenize(SQL, script) {
        let text = &script[token.range];
        let is = |word: &str| text.eq_ignore_ascii_case(word);
        match token.kind {
            // The server runs what is in there.
            TokenKind::Comment if text.starts_with("/*!") || text.starts_with("/*M!") => {
                return false;
            }
            // The next statement would count only what was sent.
            TokenKind::Word if is("FOUND_ROWS") || is("SQL_CALC_FOUND_ROWS") => return false,
            _ => changes_strings |= text.to_ascii_uppercase().contains("SQL_MODE"),
        }
    }
    if changes_strings && script.contains('\\') {
        return false;
    }
    !split_statements(SQL, script)
        .into_iter()
        .any(|range| starts_code(&script[range]))
}

/// Whether a statement is the start of a stored program or of a block.
fn starts_code(statement: &str) -> bool {
    let words: Vec<String> = Parts::of(statement)
        .tokens
        .iter()
        .map(|t| statement[t.range.clone()].to_ascii_uppercase())
        .collect();
    let has = |names: &[&str]| words.iter().any(|w| names.contains(&w.as_str()));
    match words.first().map(String::as_str) {
        Some("CREATE" | "ALTER") => has(&["PROCEDURE", "FUNCTION", "TRIGGER", "EVENT", "PACKAGE"]),
        Some("BEGIN") => words.len() > 1 && words[1] != "WORK",
        Some(
            "IF" | "CASE" | "LOOP" | "REPEAT" | "WHILE" | "FOR" | "DECLARE" | "END" | "ELSE"
            | "ELSEIF" | "WHEN",
        ) => true,
        // `label: LOOP`
        _ => words.get(1).is_some_and(|w| w == ":"),
    }
}

/// What to put where in a statement.
fn limit_of(server: DriverKind, statement: &str, most: usize) -> Option<(Range<usize>, String)> {
    if !can_limit_rows(server, statement) {
        return None;
    }
    let parts = Parts::of(statement);
    if parts.has(&["LIMIT"]) {
        return Some((parts.high_limit(most)?, most.to_string()));
    }
    // Only at the end of these has a `LIMIT` its place. An old server takes the
    // one behind `(SELECT … LIMIT 5)` instead of that 5.
    let unclear = parts.unclosed
        || parts.has(&["PROCEDURE", "INTO", "FETCH", "OFFSET"])
        || parts.is(0, "(") && !parts.has(&["UNION", "EXCEPT", "INTERSECT"]);
    let end = parts.tokens.last()?.range.end;
    (!unclear).then(|| (end..end, format!(" LIMIT {most}")))
}

/// A statement without its spaces and comments.
struct Parts<'a> {
    statement: &'a str,
    tokens: Vec<Token>,
    /// Which tokens are outside any parentheses.
    outside: Vec<usize>,
    unclosed: bool,
}

impl<'a> Parts<'a> {
    fn of(statement: &'a str) -> Self {
        let mut parts = Self {
            statement,
            tokens: tokenize(super::Dialect::MySql, statement)
                .into_iter()
                .filter(|t| !matches!(t.kind, TokenKind::Whitespace | TokenKind::Comment))
                .collect(),
            outside: Vec::new(),
            unclosed: false,
        };
        let mut depth = 0i32;
        for i in 0..parts.tokens.len() {
            if parts.is(i, "(") {
                depth += 1;
            } else if parts.is(i, ")") {
                depth -= 1;
            } else if depth == 0 {
                parts.outside.push(i);
            }
        }
        parts.unclosed = depth != 0;
        parts
    }

    fn is(&self, i: usize, word: &str) -> bool {
        self.tokens
            .get(i)
            .is_some_and(|t| self.statement[t.range.clone()].eq_ignore_ascii_case(word))
    }

    fn has(&self, words: &[&str]) -> bool {
        let mut outside = self.outside.iter();
        outside.any(|i| words.iter().any(|word| self.is(*i, word)))
    }

    /// Where the number is of a `LIMIT` above `most` at the end.
    fn high_limit(&self, most: usize) -> Option<Range<usize>> {
        let at = *self.outside.iter().rfind(|i| self.is(**i, "LIMIT"))?;
        let count = match self.tokens.len() - at - 1 {
            1 => at + 1,
            3 if self.is(at + 2, ",") => at + 3,
            3 if self.is(at + 2, "OFFSET") => at + 1,
            _ => return None,
        };
        let place = self.tokens[count].range.clone();
        let number: u64 = self.statement[place.clone()].parse().ok()?;
        (number > most as u64).then_some(place)
    }
}

/// How much of the SQL a server shows in an error, in bytes.
const SHOWN: usize = 80;

impl Limited {
    /// An error about what was sent, as if `script` itself was sent.
    pub fn said_of(&self, script: &str, message: &str) -> String {
        self.shown_of(script, message)
            .unwrap_or_else(|| message.to_string())
    }

    /// `… near 'x LIMIT 1001' at line 1`: that is what follows on the mistake,
    /// up to the end or cut off.
    fn shown_of(&self, script: &str, message: &str) -> Option<String> {
        let (before, rest) = message.split_once(" near '")?;
        let (near, line) = rest.rsplit_once("' at line ")?;
        let dots = near.len() >= SHOWN - 4 && near.ends_with("...");
        let text = if dots { &near[..near.len() - 3] } else { near };
        let text = text.trim_end_matches('\u{fffd}');
        if text.is_empty() {
            return None;
        }
        let shows_change = |at: usize| {
            let end = at + text.len();
            self.changes
                .iter()
                .any(|c| at < c.is.end && end > c.is.start)
        };
        // Up to the end is what it nearly always is.
        let last = self.sql.len().checked_sub(text.len());
        let last = last.filter(|_| self.sql.ends_with(text));
        let at = last
            .into_iter()
            .chain(self.sql.match_indices(text).map(|(at, _)| at))
            .find(|at| shows_change(*at))?;
        let mut was = script[self.place_of(at)..].to_string();
        if self
            .changes
            .iter()
            .any(|c| c.was.is_empty() && c.is.contains(&at))
        {
            // The mistake is that something is missing at the end.
            was = without_leading_space(&was).to_string();
        }
        if was.len() > SHOWN {
            let room = if dots { SHOWN - 3 } else { SHOWN };
            was.truncate(was.floor_char_boundary(room));
            was += if dots { "..." } else { "" };
        }
        Some(format!("{before} near '{was}' at line {line}"))
    }

    /// The place in the script of the user of one in what was sent.
    fn place_of(&self, at: usize) -> usize {
        let Some(change) = self.changes.iter().rfind(|c| c.is.start <= at) else {
            return at;
        };
        if at < change.is.end {
            return change.was.start;
        }
        at - change.is.end + change.was.end
    }
}

fn without_leading_space(sql: &str) -> &str {
    let first = tokenize(super::Dialect::MySql, sql)
        .into_iter()
        .find(|t| !matches!(t.kind, TokenKind::Whitespace | TokenKind::Comment));
    let rest = first.map_or("", |t| &sql[t.range.start..]);
    if rest.trim() == ";" { "" } else { rest }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::failure::explain;
    use crate::domain::{Dialect, ServerError};
    use DriverKind::{MariaDb, MySql};

    fn sent(sql: &str) -> String {
        let sent = limit_rows(MySql, sql, 501, true).sql;
        assert_eq!(limit_rows(MariaDb, sql, 501, true).sql, sent);
        sent
    }

    #[test]
    fn each_query_of_a_script_gets_a_limit() {
        for (sql, expect) in [
            ("SELECT * FROM t", "SELECT * FROM t LIMIT 501"),
            ("SELECT * FROM t -- all", "SELECT * FROM t LIMIT 501 -- all"),
            ("SELECT 1 /* x */ ;", "SELECT 1 LIMIT 501 /* x */ ;"),
            (
                "SELECT a FROM t UNION SELECT 1 ORDER BY 1",
                "SELECT a FROM t UNION SELECT 1 ORDER BY 1 LIMIT 501",
            ),
            (
                "(SELECT 1 LIMIT 5) UNION (SELECT 2)",
                "(SELECT 1 LIMIT 5) UNION (SELECT 2) LIMIT 501",
            ),
            (
                "SELECT * FROM (SELECT * FROM t LIMIT 9999) x",
                "SELECT * FROM (SELECT * FROM t LIMIT 9999) x LIMIT 501",
            ),
            (
                "WITH x AS (SELECT 1) SELECT * FROM x",
                "WITH x AS (SELECT 1) SELECT * FROM x LIMIT 501",
            ),
            (
                "UPDATE t SET a = 1; SELECT 'é;\\'' FROM t; SELECT 2",
                "UPDATE t SET a = 1; SELECT 'é;\\'' FROM t LIMIT 501; SELECT 2 LIMIT 501",
            ),
            ("SELECT * FROM t LIMIT 100000", "SELECT * FROM t LIMIT 501"),
            (
                "SELECT 1 LIMIT 9999; select 2 limit 5, 9999 -- all\n; SELECT 3 LIMIT 9999 OFFSET 7777;",
                "SELECT 1 LIMIT 501; select 2 limit 5, 501 -- all\n; SELECT 3 LIMIT 501 OFFSET 7777;",
            ),
            (
                "BEGIN; SELECT 1; COMMIT",
                "BEGIN; SELECT 1 LIMIT 501; COMMIT",
            ),
            (
                "SELECT mine(1) FROM t; SELECT 1",
                "SELECT mine(1) FROM t; SELECT 1 LIMIT 501",
            ),
        ] {
            assert_eq!(sent(sql), expect);
        }
    }

    #[test]
    fn the_highest_limit_leaves_that_of_the_user() {
        let all = |sql| limit_rows(MySql, sql, usize::MAX, true).sql;
        assert_eq!(all("SELECT 1"), "SELECT 1 LIMIT 18446744073709551615");
        for sql in [
            "SELECT 1 LIMIT 5000",
            "SELECT 1 LIMIT 5, 18446744073709551615",
        ] {
            assert_eq!(all(sql), sql);
        }
    }

    #[test]
    fn all_else_goes_as_it_is() {
        for sql in [
            "SELECT * FROM t LIMIT 501",
            "SELECT * FROM t LIMIT 9999, 5",
            "SELECT * FROM t LIMIT 5 + 5",
            "INSERT INTO t SELECT * FROM u LIMIT 9999",
            "CREATE TABLE u AS SELECT * FROM t",
            "DELETE FROM t LIMIT 9999",
            "EXPLAIN SELECT * FROM t LIMIT 9999",
            "SHOW TABLES",
            "CALL p()",
            "SELECT mine(1) FROM t LIMIT 9999",
            "SELECT * FROM t FOR UPDATE",
            "SELECT * FROM t LOCK IN SHARE MODE",
            "SELECT a FROM t INTO @a",
            "SELECT * FROM t INTO OUTFILE '/tmp/t'",
            "SELECT * FROM t PROCEDURE ANALYSE()",
            "SELECT * FROM t OFFSET 1 ROWS FETCH NEXT 5 ROWS ONLY",
            "(SELECT 1 LIMIT 5)",
            "(SELECT 1 LIMIT 9999)",
            "SELECT * FROM t; SELECT FOUND_ROWS()",
            "SELECT SQL_CALC_FOUND_ROWS * FROM t",
            "SELECT * FROM t /*! FOR UPDATE */",
            "SELECT 1; /*M! SELECT 2; */",
            "SELECT (1",
            "SELECT 1 /* open",
            "SELECT 'open",
            "CREATE PROCEDURE p() BEGIN SELECT * FROM t LIMIT 9999; SELECT 2; END",
            "CREATE FUNCTION f() RETURNS INT BEGIN SELECT 1; RETURN 1; END; SELECT 1",
            "BEGIN NOT ATOMIC SELECT 1; SELECT 2; END",
            "IF 1 THEN SELECT 1; SELECT 2; END IF",
            "x: LOOP SELECT 1; SELECT 2; END LOOP",
            "SET sql_mode = 'NO_BACKSLASH_ESCAPES'; SELECT '\\'",
            "SET sql_mode = 'NO_BACKSLASH_ESCAPES'; SELECT '\\'; SELECT '",
        ] {
            assert_eq!(sent(sql), sql);
        }
        let sql = "SELECT 'a\\b' FROM t";
        assert_eq!(limit_rows(MySql, sql, 501, false).sql, sql);
        let sql = "SELECT 'a' FROM t";
        assert_ne!(limit_rows(MySql, sql, 501, false).sql, sql);
    }

    fn said(near: &str) -> String {
        format!("You have an error; the right syntax to use near '{near}' at line 1")
    }

    #[test]
    fn an_error_shows_only_what_the_user_wrote() {
        let names = "naam, ".repeat(15);
        let long = format!("SELECT == {names}id FROM t LIMIT 5000; SELECT 1");
        let shown = &long[7..];
        for (sql, near, expect) in [
            (
                "SELECT id FROM t WHERE a == 'x' ORDER BY id LIMIT 5000",
                "== 'x' ORDER BY id LIMIT 501",
                "== 'x' ORDER BY id LIMIT 5000",
            ),
            (
                "SELECT id FROM t WHERE a == 'x'",
                "== 'x' LIMIT 501",
                "== 'x'",
            ),
            ("SELECT id FROM t WHERE", "LIMIT 501", ""),
            ("SELECT id FROM t WHERE -- x", "LIMIT 501 -- x", ""),
            ("SELECT id FROM t WHERE ;", "LIMIT 501 ;", ""),
            (
                "SELECT 1 LIMIT 5000; SELECT == 2; SELECT 3",
                "== 2 LIMIT 501; SELECT 3 LIMIT 501",
                "== 2; SELECT 3",
            ),
            // The user did write these.
            ("SELECT == 1 LIMIT 5", "== 1 LIMIT 5", "== 1 LIMIT 5"),
            (
                "SELEC 1 LIMIT 501",
                "SELEC 1 LIMIT 501",
                "SELEC 1 LIMIT 501",
            ),
            // Cut off by the server, before and in the LIMIT.
            (&long, &shown[..80], &shown[..80]),
        ] {
            let limited = limit_rows(MySql, sql, 501, true);
            assert_eq!(limited.said_of(sql, &said(near)), said(expect), "{sql}");
        }
        let limited = limit_rows(MySql, "SELECT id FROM t LIMIT 5000", 501, true);
        let other = "Unknown column 'LIMIT 501' in 'field list'";
        assert_eq!(limited.said_of("SELECT id FROM t LIMIT 5000", other), other);
    }

    #[test]
    fn a_cut_error_keeps_its_length() {
        let list = "x".repeat(66);
        let sql = format!("SELECT == {list} FROM t");
        let limited = limit_rows(MySql, &sql, 501, true);
        let at = limited.sql.find("==").unwrap();
        for dots in ["", "..."] {
            let near = format!("{}{dots}", &limited.sql[at..at + 80 - dots.len()]);
            assert_eq!(limited.said_of(&sql, &said(&near)), said(&sql[7..]));
        }
        // It becomes longer than what the server shows.
        let sql = format!("SELECT == {} LIMIT 500000000", "x".repeat(62));
        let limited = limit_rows(MySql, &sql, 501, true);
        let near = &limited.sql[7..];
        assert!(near.len() < 80 && sql.len() - 7 > 80, "{}", near.len());
        assert_eq!(limited.said_of(&sql, &said(near)), said(&sql[7..87]));
    }

    #[test]
    fn the_mark_and_the_tip_are_as_without_a_limit() {
        for tail in ["", " LIMIT 1000", " LIMIT 5000"] {
            let sql = format!("SELECT id, naam FROM groot WHERE naam == 'x' ORDER BY id{tail}");
            let limited = limit_rows(MySql, &sql, 1001, true);
            let near = &limited.sql[limited.sql.find("==").unwrap()..];
            let error = ServerError {
                message: limited.said_of(&sql, &said(near)),
                code: Some("1064".into()),
                ..ServerError::default()
            };
            let explained = explain(Dialect::MySql, &sql, &error);
            assert_eq!(&sql[explained.place.unwrap()], "==", "{tail}");
            assert!(explained.tip.is_some_and(|tip| tip.contains('=')), "{tail}");
        }
    }
}
