//! The statements of a script.

use std::ops::Range;

use super::{Dialect, TokenKind, tokenize};

/// Byte ranges of all non-empty statements (without the `;`).
///
/// For PostgreSQL an unclosed `(` or function body takes in what follows. That
/// is safe: the server refuses more than one command in a prepared statement.
pub fn split_statements(dialect: Dialect, text: &str) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut current: Option<Range<usize>> = None;
    let mut nesting = Nesting::default();
    for tok in tokenize(dialect, text) {
        if dialect == Dialect::Postgres {
            nesting.follow(tok.kind, &text[tok.range.clone()]);
        }
        match tok.kind {
            TokenKind::Semicolon if nesting.is_none() => {
                nesting = Nesting::default();
                if let Some(r) = current.take() {
                    out.push(r);
                }
            }
            TokenKind::Whitespace | TokenKind::Comment => {}
            _ => match &mut current {
                Some(r) => r.end = tok.range.end,
                None => current = Some(tok.range.clone()),
            },
        }
    }
    out.extend(current);
    out
}

/// How deep a PostgreSQL statement is in constructs that hold a `;` of their
/// own: parentheses (`CREATE RULE … DO (a; b)`) and the `BEGIN ATOMIC` body
/// of a function. The rules are those of psql.
#[derive(Default)]
struct Nesting {
    parens: usize,
    body: usize,
    /// The first words of the statement, as many as it takes to know that it
    /// creates a function or procedure.
    head: Vec<String>,
}

impl Nesting {
    fn is_none(&self) -> bool {
        self.parens == 0 && self.body == 0
    }

    fn follow(&mut self, kind: TokenKind, text: &str) {
        match kind {
            TokenKind::Punct if text == "(" => self.parens += 1,
            TokenKind::Punct if text == ")" => self.parens = self.parens.saturating_sub(1),
            TokenKind::Keyword | TokenKind::Word if self.parens == 0 => {
                let word = text.to_ascii_uppercase();
                if self.creates_routine() {
                    match word.as_str() {
                        "BEGIN" => self.body += 1,
                        "CASE" if self.body > 0 => self.body += 1,
                        "END" => self.body = self.body.saturating_sub(1),
                        _ => {}
                    }
                } else if self.head.len() < 4 {
                    self.head.push(word);
                }
            }
            _ => {}
        }
    }

    fn creates_routine(&self) -> bool {
        let head: Vec<&str> = self.head.iter().map(String::as_str).collect();
        matches!(
            head[..],
            ["CREATE", "FUNCTION" | "PROCEDURE"]
                | ["CREATE", "OR", "REPLACE", "FUNCTION" | "PROCEDURE"]
        )
    }
}

/// The statement the cursor (a byte offset) is in or directly after.
pub fn statement_at(dialect: Dialect, text: &str, cursor: usize) -> Option<Range<usize>> {
    let stmts = split_statements(dialect, text);
    // Prefer the statement the cursor is in, or just after (before the next one).
    let mut best: Option<Range<usize>> = None;
    for r in stmts {
        if r.start <= cursor {
            best = Some(r);
        } else {
            // The cursor is before this statement: take it if nothing came earlier.
            return best.or(Some(r));
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::sql::testing::split_statements;

    fn statement_at(text: &str, cursor: usize) -> Option<Range<usize>> {
        super::statement_at(Dialect::MySql, text, cursor)
    }

    #[test]
    fn splits_respecting_strings_and_comments() {
        let sql = "SELECT ';' AS x; -- a;b\nSELECT 2 /* ; */;\n\n  UPDATE t SET a = 1";
        let parts: Vec<&str> = split_statements(sql).into_iter().map(|r| &sql[r]).collect();
        assert_eq!(
            parts,
            vec!["SELECT ';' AS x", "SELECT 2", "UPDATE t SET a = 1"]
        );
    }

    #[test]
    fn finds_statement_under_cursor() {
        let sql = "SELECT 1;\nSELECT 2;\n\nSELECT 3";
        let at = |pos| statement_at(sql, pos).map(|r| &sql[r]);
        assert_eq!(at(0), Some("SELECT 1"));
        assert_eq!(at(9), Some("SELECT 1")); // right after the ;
        assert_eq!(at(12), Some("SELECT 2"));
        assert_eq!(at(sql.len()), Some("SELECT 3"));
    }

    #[test]
    fn handles_escaped_quotes() {
        let sql = r"SELECT 'it''s', 'a\'b'; SELECT `we``ird`";
        assert_eq!(split_statements(sql).len(), 2);
    }
}

#[cfg(test)]
mod postgres_tests {
    use super::*;
    use crate::domain::sql::testing::postgres::statements;
    use Dialect::Postgres;

    #[test]
    fn strings_and_comments_do_not_split() {
        for sql in [
            "SELECT $$ ; DELETE FROM t $$",
            "SELECT $a$ $$ ; $a$",
            r"SELECT E'a\'; DELETE FROM t; --'",
            "SELECT E'a'\n'b\\'; DELETE FROM t; --'",
            "SELECT 1 /* /* */ ; DELETE FROM t */ + 1",
            r#"SELECT "a;b""#,
            "DO $$ BEGIN DELETE FROM t; END $$",
        ] {
            assert_eq!(statements(sql), [sql]);
        }
        assert_eq!(
            statements(r"SELECT 'a\'; DELETE FROM t; --'"),
            [r"SELECT 'a\'", "DELETE FROM t"]
        );
    }

    #[test]
    fn a_semicolon_in_parentheses_does_not_split() {
        let rule = "CREATE RULE r AS ON INSERT TO t DO (DELETE FROM a; DELETE FROM b)";
        assert_eq!(statements(&format!("{rule}; SELECT 1")), [rule, "SELECT 1"]);
        // A stray `)` does not hide the next `;`.
        assert_eq!(
            statements("SELECT 1); SELECT (2)"),
            ["SELECT 1)", "SELECT (2)"]
        );
    }

    #[test]
    fn a_begin_atomic_body_does_not_split() {
        for head in [
            "CREATE FUNCTION f() RETURNS int",
            "create or replace function f() RETURNS int",
            "CREATE PROCEDURE p()",
            "CREATE OR REPLACE PROCEDURE p()",
        ] {
            let create =
                format!("{head} BEGIN ATOMIC SELECT CASE WHEN true THEN 1 END; SELECT 2; END");
            assert_eq!(
                statements(&format!("{create}; SELECT 3")),
                [&create, "SELECT 3"]
            );
        }
    }

    #[test]
    fn begin_and_case_mean_nothing_elsewhere() {
        assert_eq!(
            statements("BEGIN; SELECT CASE WHEN true THEN 1 END; END; SELECT 1"),
            [
                "BEGIN",
                "SELECT CASE WHEN true THEN 1 END",
                "END",
                "SELECT 1"
            ]
        );
        // A CASE before the body, and an END without one.
        assert_eq!(
            statements("CREATE FUNCTION f() RETURN CASE WHEN true THEN 1 END; SELECT 1").len(),
            2
        );
        assert_eq!(statements("CREATE TABLE begin (a int); SELECT 1").len(), 2);
        // Each statement starts afresh.
        assert_eq!(
            statements("CREATE FUNCTION f() RETURN 1; BEGIN; SELECT 1").len(),
            3
        );
    }

    #[test]
    fn the_statement_under_the_cursor_is_the_whole_one() {
        let sql = "CREATE PROCEDURE p() BEGIN ATOMIC SELECT 1; SELECT 2; END; SELECT 3";
        let at = |needle| statement_at(Postgres, sql, sql.find(needle).unwrap()).map(|r| &sql[r]);
        assert_eq!(at("SELECT 2"), sql.strip_suffix("; SELECT 3"));
        assert_eq!(at("SELECT 3"), Some("SELECT 3"));
    }
}
