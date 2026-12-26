//! Small SQL tokenizer: used for syntax highlighting and to find the statement
//! under the cursor (Ctrl+Enter, like in DBeaver).

use std::ops::Range;

use super::Dialect;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TokenKind {
    Whitespace,
    Comment,
    String,
    QuotedIdent,
    Number,
    Keyword,
    Word,
    Semicolon,
    Punct,
}

#[derive(Clone, Debug)]
pub struct Token {
    pub kind: TokenKind,
    pub range: Range<usize>,
}

const KEYWORDS: &[&str] = &[
    "ADD",
    "ALL",
    "ALTER",
    "AND",
    "ANY",
    "AS",
    "ASC",
    "AUTO_INCREMENT",
    "BEGIN",
    "BETWEEN",
    "BIGINT",
    "BINARY",
    "BLOB",
    "BOOLEAN",
    "BY",
    "CASCADE",
    "CASE",
    "CHAR",
    "CHARSET",
    "CHECK",
    "COLLATE",
    "COLUMN",
    "COMMIT",
    "CONSTRAINT",
    "CREATE",
    "CROSS",
    "DATABASE",
    "DATABASES",
    "DATE",
    "DATETIME",
    "DECIMAL",
    "DEFAULT",
    "DELETE",
    "DESC",
    "DESCRIBE",
    "DISTINCT",
    "DOUBLE",
    "DROP",
    "ELSE",
    "END",
    "ENGINE",
    "ENUM",
    "EXISTS",
    "EXPLAIN",
    "FALSE",
    "FLOAT",
    "FOREIGN",
    "FROM",
    "FULL",
    "FUNCTION",
    "GROUP",
    "HAVING",
    "IF",
    "IGNORE",
    "IN",
    "INDEX",
    "INNER",
    "INSERT",
    "INT",
    "INTEGER",
    "INTERVAL",
    "INTO",
    "IS",
    "JOIN",
    "JSON",
    "KEY",
    "LEFT",
    "LIKE",
    "LIMIT",
    "LONGTEXT",
    "MEDIUMTEXT",
    "MODIFY",
    "NOT",
    "NULL",
    "OFFSET",
    "ON",
    "OR",
    "ORDER",
    "OUTER",
    "OVER",
    "PARTITION",
    "PRIMARY",
    "PROCEDURE",
    "REFERENCES",
    "RENAME",
    "REPLACE",
    "RIGHT",
    "ROLLBACK",
    "SCHEMA",
    "SELECT",
    "SET",
    "SHOW",
    "SMALLINT",
    "START",
    "TABLE",
    "TABLES",
    "TEXT",
    "THEN",
    "TIMESTAMP",
    "TINYINT",
    "TO",
    "TRANSACTION",
    "TRIGGER",
    "TRUE",
    "TRUNCATE",
    "UNION",
    "UNIQUE",
    "UNSIGNED",
    "UPDATE",
    "USE",
    "USING",
    "VALUES",
    "VARCHAR",
    "VIEW",
    "WHEN",
    "WHERE",
    "WINDOW",
    "WITH",
];

fn is_keyword(word: &str) -> bool {
    let upper = word.to_ascii_uppercase();
    KEYWORDS.binary_search(&upper.as_str()).is_ok()
}

/// Lexer state at a line boundary, for constructs that can span lines.
/// Used by the editor's line-by-line syntax highlighter.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum LexState {
    #[default]
    Normal,
    /// Inside a `/* ... */` comment.
    BlockComment,
    /// Inside a comment in a comment, this many deep (2 and up). PostgreSQL
    /// nests them.
    NestedComment(u32),
    /// Inside a quoted string or identifier opened with this quote byte.
    Quoted(u8),
    /// Inside a PostgreSQL `E'...'` string, where a backslash escapes.
    EscapeQuoted,
    /// Inside a PostgreSQL `$tag$ ... $tag$` string, with this tag.
    DollarQuoted(String),
}

pub fn tokenize(dialect: Dialect, text: &str) -> Vec<Token> {
    tokenize_with_state(dialect, text).0
}

/// Tokenizes one line of a larger text, given the lexer state at the start of
/// the line. Returns the tokens (with ranges relative to `line`) and the state
/// at the end of the line.
pub fn tokenize_line(dialect: Dialect, line: &str, state: LexState) -> (Vec<Token>, LexState) {
    // Re-open the unterminated construct with a synthetic prefix, then strip it.
    let prefix = match state {
        LexState::Normal => String::new(),
        LexState::BlockComment => "/*".to_string(),
        LexState::NestedComment(depth) => "/*".repeat(depth as usize),
        LexState::Quoted(q) => (q as char).to_string(),
        LexState::EscapeQuoted => "E'".to_string(),
        LexState::DollarQuoted(tag) => format!("${tag}$"),
    };
    if prefix.is_empty() {
        return tokenize_with_state(dialect, line);
    }
    let full = format!("{prefix}{line}");
    let (tokens, end) = tokenize_with_state(dialect, &full);
    let shift = prefix.len();
    let tokens = tokens
        .into_iter()
        .filter_map(|t| {
            let range = t.range.start.saturating_sub(shift)..t.range.end.saturating_sub(shift);
            (!range.is_empty()).then_some(Token {
                kind: t.kind,
                range,
            })
        })
        .collect();
    (tokens, end)
}

// PostgreSQL still reads as MySQL here, and so in everything below.
fn tokenize_with_state(_dialect: Dialect, text: &str) -> (Vec<Token>, LexState) {
    let bytes = text.as_bytes();
    let mut tokens = Vec::new();
    let mut end_state = LexState::Normal;
    let mut i = 0;

    while i < bytes.len() {
        let start = i;
        let c = bytes[i];
        let next = bytes.get(i + 1).copied();
        let kind = match c {
            b' ' | b'\t' | b'\r' | b'\n' => {
                while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                    i += 1;
                }
                TokenKind::Whitespace
            }
            // `-- ` (MySQL requires whitespace or end of line after the dashes) and `#`.
            b'-' if next == Some(b'-')
                && bytes.get(i + 2).is_none_or(|b| b.is_ascii_whitespace()) =>
            {
                i = text[i..].find('\n').map(|p| i + p).unwrap_or(text.len());
                TokenKind::Comment
            }
            b'#' => {
                i = text[i..].find('\n').map(|p| i + p).unwrap_or(text.len());
                TokenKind::Comment
            }
            b'/' if next == Some(b'*') => {
                match text[i + 2..].find("*/") {
                    Some(p) => i = i + 2 + p + 2,
                    None => {
                        i = text.len();
                        end_state = LexState::BlockComment;
                    }
                }
                TokenKind::Comment
            }
            b'\'' | b'"' | b'`' => {
                let quote = c;
                let mut closed = false;
                i += 1;
                while i < bytes.len() {
                    if bytes[i] == b'\\' && quote != b'`' {
                        i += 2;
                        continue;
                    }
                    if bytes[i] == quote {
                        // A doubled quote is an escape.
                        if bytes.get(i + 1) == Some(&quote) {
                            i += 2;
                            continue;
                        }
                        i += 1;
                        closed = true;
                        break;
                    }
                    i += 1;
                }
                i = i.min(bytes.len());
                if !closed {
                    end_state = LexState::Quoted(quote);
                }
                if quote == b'`' {
                    TokenKind::QuotedIdent
                } else {
                    TokenKind::String
                }
            }
            b'0'..=b'9' => {
                while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'.') {
                    i += 1;
                }
                TokenKind::Number
            }
            b';' => {
                i += 1;
                TokenKind::Semicolon
            }
            c if c.is_ascii_alphabetic() || c == b'_' || c == b'@' || c >= 0x80 => {
                while i < bytes.len()
                    && (bytes[i].is_ascii_alphanumeric()
                        || bytes[i] == b'_'
                        || bytes[i] == b'$'
                        || bytes[i] == b'@'
                        || bytes[i] >= 0x80)
                {
                    i += 1;
                }
                if is_keyword(&text[start..i]) {
                    TokenKind::Keyword
                } else {
                    TokenKind::Word
                }
            }
            _ => {
                // A single (possibly multi-byte) character.
                i += text[i..].chars().next().map_or(1, char::len_utf8);
                TokenKind::Punct
            }
        };
        tokens.push(Token {
            kind,
            range: start..i,
        });
    }
    (tokens, end_state)
}

/// Byte ranges of all non-empty statements (without the `;`).
pub fn split_statements(dialect: Dialect, text: &str) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut current: Option<Range<usize>> = None;
    for tok in tokenize(dialect, text) {
        match tok.kind {
            TokenKind::Semicolon => {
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

/// Statement kinds that only read. A statement counts as reading only when it
/// starts with one of these and contains nothing that writes (see `is_write`).
const READ_STARTS: &[&str] = &[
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
pub fn is_write(dialect: Dialect, statement: &str) -> bool {
    let mut words: Vec<String> = Vec::new();
    for tok in tokenize(dialect, statement) {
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

/// The statements in `sql` that may change something (see `is_write`).
pub fn write_statements(dialect: Dialect, sql: &str) -> Vec<&str> {
    split_statements(dialect, sql)
        .into_iter()
        .map(|r| &sql[r])
        .filter(|s| is_write(dialect, s))
        .collect()
}

/// The statements in `sql` that are an `UPDATE` or `DELETE` without a `WHERE`
/// of their own, so they change or remove every row of their table. A `WHERE`
/// inside parentheses (a subquery), a string, a quoted identifier or a comment
/// does not count. `LIMIT` alone does not make a statement bounded.
pub fn unbounded_writes(dialect: Dialect, sql: &str) -> Vec<&str> {
    split_statements(dialect, sql)
        .into_iter()
        .map(|r| &sql[r])
        .filter(|s| is_unbounded_write(dialect, s))
        .collect()
}

fn is_unbounded_write(dialect: Dialect, statement: &str) -> bool {
    let words = top_level_words(dialect, statement);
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

/// The words of `statement` outside any parentheses, upper-cased. Strings,
/// quoted identifiers, comments and numbers are left out.
fn top_level_words(dialect: Dialect, statement: &str) -> Vec<String> {
    let mut depth = 0usize;
    let mut words = Vec::new();
    for tok in tokenize(dialect, statement) {
        let text = &statement[tok.range.clone()];
        match tok.kind {
            TokenKind::Punct if text == "(" => depth += 1,
            TokenKind::Punct if text == ")" => depth = depth.saturating_sub(1),
            TokenKind::Keyword | TokenKind::Word if depth == 0 => {
                words.push(text.to_ascii_uppercase());
            }
            _ => {}
        }
    }
    words
}

/// Whether a statement changes table data, the kind of change a transaction
/// can roll back. Narrower than [`is_write`]: `SET`, `KILL`, DDL and the like
/// are not counted. An executable comment counts, as it may hide anything.
pub fn changes_data(dialect: Dialect, statement: &str) -> bool {
    if !is_write(dialect, statement) {
        return false;
    }
    match top_level_words(dialect, statement).first() {
        None => true,
        Some(w) => {
            matches!(
                w.as_str(),
                "INSERT" | "UPDATE" | "DELETE" | "REPLACE" | "LOAD" | "CALL" | "EXECUTE"
            ) || READ_STARTS.contains(&w.as_str())
        }
    }
}

/// Whether a statement sets how transactions work: `SET [SESSION]
/// TRANSACTION …` or `SET autocommit = …`. Such a statement must run outside
/// a transaction the app starts on its own.
pub fn configures_transactions(dialect: Dialect, statement: &str) -> bool {
    let words = top_level_words(dialect, statement);
    if words.first().map(String::as_str) != Some("SET") {
        return false;
    }
    words[1..].iter().any(|w| {
        let name = w.trim_start_matches('@');
        name == "TRANSACTION" || name.rsplit('.').next() == Some("AUTOCOMMIT")
    })
}

/// What a statement does to an open transaction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TxEffect {
    /// Nothing: it runs inside the transaction (or outside one).
    None,
    /// `BEGIN` or `START TRANSACTION`.
    Begin,
    /// `COMMIT`.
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
    let words = top_level_words(dialect, statement);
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

    // The MySQL tests from before there were dialects call these.
    fn split_statements(text: &str) -> Vec<Range<usize>> {
        super::split_statements(Dialect::MySql, text)
    }

    fn statement_at(text: &str, cursor: usize) -> Option<Range<usize>> {
        super::statement_at(Dialect::MySql, text, cursor)
    }

    fn tokenize_line(line: &str, state: LexState) -> (Vec<Token>, LexState) {
        super::tokenize_line(Dialect::MySql, line, state)
    }

    fn is_write(sql: &str) -> bool {
        super::is_write(Dialect::MySql, sql)
    }

    fn write_statements(sql: &str) -> Vec<&str> {
        super::write_statements(Dialect::MySql, sql)
    }

    fn unbounded_writes(sql: &str) -> Vec<&str> {
        super::unbounded_writes(Dialect::MySql, sql)
    }

    fn changes_data(sql: &str) -> bool {
        super::changes_data(Dialect::MySql, sql)
    }

    fn configures_transactions(sql: &str) -> bool {
        super::configures_transactions(Dialect::MySql, sql)
    }

    fn transaction_effect(sql: &str) -> TxEffect {
        super::transaction_effect(Dialect::MySql, sql)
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
    fn keywords_are_sorted() {
        let mut sorted = KEYWORDS.to_vec();
        sorted.sort();
        assert_eq!(
            sorted, KEYWORDS,
            "KEYWORDS must be sorted for binary_search"
        );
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

    #[test]
    fn line_tokenizer_carries_state_across_lines() {
        let (t1, s1) = tokenize_line("SELECT /* start", LexState::Normal);
        assert_eq!(s1, LexState::BlockComment);
        assert_eq!(t1.last().unwrap().kind, TokenKind::Comment);

        let (t2, s2) = tokenize_line("still comment */ FROM 'abc", s1);
        assert_eq!(t2[0].kind, TokenKind::Comment);
        assert_eq!(t2[0].range, 0..16);
        assert_eq!(s2, LexState::Quoted(b'\''));

        let (t3, s3) = tokenize_line("def' x", s2);
        assert_eq!(t3[0].kind, TokenKind::String);
        assert_eq!(t3[0].range, 0..4);
        assert_eq!(s3, LexState::Normal);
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

    #[test]
    fn a_line_starting_inside_any_construct_keeps_its_ranges() {
        for state in [
            LexState::NestedComment(3),
            LexState::EscapeQuoted,
            LexState::DollarQuoted("tag".into()),
        ] {
            for line in ["", "a", "é' */ $tag$ x"] {
                let (tokens, _) = super::tokenize_line(Dialect::Postgres, line, state.clone());
                for t in tokens {
                    assert!(
                        line.get(t.range.clone()).is_some(),
                        "{state:?} {line:?} {t:?}"
                    );
                }
            }
        }
    }
}
