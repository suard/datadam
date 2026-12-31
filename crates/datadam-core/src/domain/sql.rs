//! Small SQL tokenizer: used for syntax highlighting and to find the statement
//! under the cursor (Ctrl+Enter, like in DBeaver).

use std::ops::Range;

use super::calls::calls_only_known;
use super::{Dialect, DriverKind};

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

/// What PostgreSQL has on top of [`KEYWORDS`].
const POSTGRES_KEYWORDS: &[&str] = &[
    "ABORT",
    "ANALYZE",
    "ARRAY",
    "BIGSERIAL",
    "BOOL",
    "BYTEA",
    "CALL",
    "CLUSTER",
    "COMMENT",
    "CONCURRENTLY",
    "CONFLICT",
    "COPY",
    "CURRENT_DATE",
    "CURRENT_TIMESTAMP",
    "DO",
    "DOMAIN",
    "EXCEPT",
    "EXCLUDE",
    "EXTENSION",
    "FETCH",
    "FILTER",
    "FOR",
    "GENERATED",
    "GRANT",
    "IDENTITY",
    "ILIKE",
    "INHERITS",
    "INTERSECT",
    "JSONB",
    "LANGUAGE",
    "LATERAL",
    "MATERIALIZED",
    "MERGE",
    "NOTHING",
    "NULLS",
    "NUMERIC",
    "ONLY",
    "OWNER",
    "POLICY",
    "REAL",
    "RECURSIVE",
    "REFRESH",
    "REINDEX",
    "RETURNING",
    "RETURNS",
    "REVOKE",
    "ROW",
    "ROWS",
    "SAVEPOINT",
    "SEQUENCE",
    "SERIAL",
    "SIMILAR",
    "SMALLSERIAL",
    "TABLESAMPLE",
    "TEMP",
    "TEMPORARY",
    "TIME",
    "TIMESTAMPTZ",
    "TIMETZ",
    "TYPE",
    "UNLOGGED",
    "UUID",
    "VACUUM",
    "VARYING",
    "XML",
    "ZONE",
];

fn is_keyword(dialect: Dialect, word: &str) -> bool {
    let upper = word.to_ascii_uppercase();
    let is_in = |list: &[&str]| list.binary_search(&upper.as_str()).is_ok();
    is_in(KEYWORDS) || dialect == Dialect::Postgres && is_in(POSTGRES_KEYWORDS)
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

/// `text` with its line breaks as spaces, to put it behind `before` in a text
/// of one line. `None` when a break means something there: it ends a comment,
/// or it is a part of a string or a quoted name.
pub fn on_one_line(dialect: Dialect, before: &str, text: &str) -> Option<String> {
    const BREAKS: [char; 2] = ['\r', '\n'];
    let text = text.trim_matches(BREAKS);
    if !text.contains(BREAKS) {
        return Some(text.to_string());
    }
    let full = format!("{before}{text}");
    let mut line = String::with_capacity(text.len());
    let mut after_line_comment = false;
    for token in tokenize(dialect, &full) {
        let whole = &full[token.range.clone()];
        let part = &full[token.range.start.max(before.len())..token.range.end.max(before.len())];
        let breaks = part.contains(BREAKS);
        if after_line_comment && !part.is_empty() {
            return None;
        }
        match token.kind {
            TokenKind::Whitespace if breaks => line.push(' '),
            TokenKind::Comment if !whole.starts_with("/*") => {
                // It ends at a `\n`, and a `\r` before that is still in it.
                line.push_str(part.trim_end_matches('\r'));
                after_line_comment = token.range.end < full.len();
            }
            TokenKind::Comment if breaks => {
                line.push_str(&part.replace("\r\n", " ").replace(BREAKS, " "));
            }
            _ if breaks => return None,
            _ => line.push_str(part),
        }
    }
    Some(line)
}

/// Whether what comes behind `text` on the same line is a part of a comment.
pub fn ends_in_line_comment(dialect: Dialect, text: &str) -> bool {
    tokenize(dialect, text)
        .last()
        .is_some_and(|t| t.kind == TokenKind::Comment && !text[t.range.clone()].starts_with("/*"))
}

fn tokenize_with_state(dialect: Dialect, text: &str) -> (Vec<Token>, LexState) {
    let mut lexer = Lexer::new(dialect, text);
    let mut tokens = Vec::new();
    for mut token in &mut lexer {
        if token.kind == TokenKind::Word && is_keyword(dialect, &text[token.range.clone()]) {
            token.kind = TokenKind::Keyword;
        }
        tokens.push(token);
    }
    (tokens, lexer.state)
}

/// Reads tokens one by one. A keyword comes as a [`TokenKind::Word`]: looking
/// every word up takes longer than everything else.
pub(crate) struct Lexer<'a> {
    dialect: Dialect,
    text: &'a str,
    at: usize,
    state: LexState,
    /// A PostgreSQL `E'...'` string goes on in a next `'...'` when only
    /// whitespace with a newline and `--` comments are in between.
    after_escape_string: bool,
    newline_since: bool,
}

impl Iterator for Lexer<'_> {
    type Item = Token;

    // Without `inline(always)` here, on `next_mysql` and on `next_postgres`, reading a
    // long script takes twice as long.
    #[inline(always)]
    fn next(&mut self) -> Option<Token> {
        (self.at < self.text.len()).then(|| match self.dialect {
            Dialect::MySql => self.next_mysql(),
            Dialect::Postgres => self.next_postgres(),
        })
    }
}

impl<'a> Lexer<'a> {
    pub(crate) fn new(dialect: Dialect, text: &'a str) -> Self {
        Self {
            dialect,
            text,
            at: 0,
            state: LexState::Normal,
            after_escape_string: false,
            newline_since: false,
        }
    }

    /// What the last token leaves open, once there are no more.
    pub(crate) fn into_state(self) -> LexState {
        self.state
    }

    #[inline(always)]
    fn next_mysql(&mut self) -> Token {
        let text = self.text;
        let bytes = text.as_bytes();
        let mut i = self.at;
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
                        self.state = LexState::BlockComment;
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
                    self.state = LexState::Quoted(quote);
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
                while i < bytes.len() && IN_MYSQL_WORD[bytes[i] as usize] {
                    i += 1;
                }
                TokenKind::Word
            }
            _ => {
                // A single (possibly multi-byte) character.
                i += text[i..].chars().next().map_or(1, char::len_utf8);
                TokenKind::Punct
            }
        };
        self.at = i;
        Token {
            kind,
            range: start..i,
        }
    }

    #[inline(always)]
    fn next_postgres(&mut self) -> Token {
        let text = self.text;
        let bytes = text.as_bytes();
        let mut i = self.at;
        let start = i;
        let c = bytes[i];
        let next = bytes.get(i + 1).copied();
        let kind = match c {
            b' ' | b'\t' | b'\r' | b'\n' | 0x0b | 0x0c => {
                while i < bytes.len() && matches!(bytes[i], b' ' | b'\t'..=b'\r') {
                    self.newline_since |= matches!(bytes[i], b'\r' | b'\n');
                    i += 1;
                }
                TokenKind::Whitespace
            }
            b'-' if next == Some(b'-') => {
                i = text[i..].find(['\r', '\n']).map_or(text.len(), |p| i + p);
                TokenKind::Comment
            }
            b'/' if next == Some(b'*') => {
                let (end, depth) = nested_comment_end(bytes, i);
                i = end;
                match depth {
                    0 => {}
                    1 => self.state = LexState::BlockComment,
                    _ => self.state = LexState::NestedComment(depth),
                }
                self.after_escape_string = false;
                TokenKind::Comment
            }
            b'\'' | b'"' | b'e' | b'E' if c == b'\'' || c == b'"' || next == Some(b'\'') => {
                let escapes = match c {
                    b'"' => false,
                    b'\'' => self.after_escape_string && self.newline_since,
                    _ => true,
                };
                let quote = if c == b'"' { b'"' } else { b'\'' };
                let open = if c == quote { i + 1 } else { i + 2 };
                let (end, closed) = quoted_end(bytes, open, quote, escapes);
                i = end;
                if !closed {
                    self.state = if escapes {
                        LexState::EscapeQuoted
                    } else {
                        LexState::Quoted(quote)
                    };
                }
                self.after_escape_string = escapes;
                self.newline_since = false;
                if quote == b'"' {
                    TokenKind::QuotedIdent
                } else {
                    TokenKind::String
                }
            }
            b'$' if dollar_tag(&text[i..]).is_some() => {
                let tag = dollar_tag(&text[i..]).unwrap_or_default();
                let delimiter = &text[i..i + tag.len() + 2];
                let body = i + delimiter.len();
                match text[body..].find(delimiter) {
                    Some(p) => i = body + p + delimiter.len(),
                    None => {
                        i = text.len();
                        self.state = LexState::DollarQuoted(tag.to_string());
                    }
                }
                TokenKind::String
            }
            b'0'..=b'9' => {
                i = number_end(bytes, i);
                TokenKind::Number
            }
            b';' => {
                i += 1;
                TokenKind::Semicolon
            }
            c if is_word_start(c) => {
                while i < bytes.len() && IN_POSTGRES_WORD[bytes[i] as usize] {
                    i += 1;
                }
                TokenKind::Word
            }
            _ => {
                // Always one byte: anything above ASCII is part of a word.
                i += 1;
                TokenKind::Punct
            }
        };
        if !matches!(
            kind,
            TokenKind::Whitespace | TokenKind::Comment | TokenKind::String
        ) {
            self.after_escape_string = false;
        }
        self.at = i;
        Token {
            kind,
            range: start..i,
        }
    }
}

/// The bytes that a word can go on with. A table, as this is asked for most bytes
/// of a script.
const IN_MYSQL_WORD: [bool; 256] = {
    let mut table = IN_POSTGRES_WORD;
    table[b'@' as usize] = true;
    table
};
const IN_POSTGRES_WORD: [bool; 256] = {
    let mut table = [false; 256];
    let mut b = 0;
    while b < table.len() {
        let byte = b as u8;
        table[b] = is_word_start(byte) || byte.is_ascii_digit() || byte == b'$';
        b += 1;
    }
    table
};

/// Whether PostgreSQL lets a word start with this byte.
const fn is_word_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_' || b >= 0x80
}

/// Where the comment that opens at `i` ends, and how many levels are still
/// open there (0 unless the text ends first).
fn nested_comment_end(bytes: &[u8], mut i: usize) -> (usize, u32) {
    let mut depth = 0;
    while i < bytes.len() {
        match bytes[i..] {
            [b'/', b'*', ..] => {
                depth += 1;
                i += 2;
            }
            [b'*', b'/', ..] => {
                depth -= 1;
                i += 2;
                if depth == 0 {
                    break;
                }
            }
            _ => i += 1,
        }
    }
    (i, depth)
}

/// Where the string or name whose text starts at `i` ends (past its closing
/// `quote`), and whether it is closed at all.
fn quoted_end(bytes: &[u8], mut i: usize, quote: u8, escapes: bool) -> (usize, bool) {
    while i < bytes.len() {
        if bytes[i] == b'\\' && escapes {
            i += 2;
        } else if bytes[i] != quote {
            i += 1;
        } else if bytes.get(i + 1) == Some(&quote) {
            i += 2;
        } else {
            return (i + 1, true);
        }
    }
    (bytes.len(), false)
}

/// The tag of the `$tag$` that `text` starts with, if it does.
fn dollar_tag(text: &str) -> Option<&str> {
    let (tag, _) = text.strip_prefix('$')?.split_once('$')?;
    let is_tag = tag.bytes().all(|b| is_word_start(b) || b.is_ascii_digit())
        && !tag.starts_with(|c: char| c.is_ascii_digit());
    is_tag.then_some(tag)
}

/// Where the number that starts at `i` ends. Letters that are not part of it
/// are left alone: servers up to version 14 read `1INTO` as two tokens.
fn number_end(bytes: &[u8], mut i: usize) -> usize {
    let digit_at =
        |i: usize, radix: u32| bytes.get(i).is_some_and(|b| (*b as char).is_digit(radix));
    let radix = match bytes.get(i + 1) {
        Some(b'x' | b'X') => 16,
        Some(b'o' | b'O') => 8,
        Some(b'b' | b'B') => 2,
        _ => 10,
    };
    if radix != 10 && bytes[i] == b'0' && digit_at(i + 2, radix) {
        i += 2;
        while digit_at(i, radix) || bytes.get(i) == Some(&b'_') && digit_at(i + 1, radix) {
            i += 1;
        }
        return i;
    }
    loop {
        i += match bytes.get(i) {
            Some(b'0'..=b'9' | b'.') => 1,
            Some(b'_') if digit_at(i + 1, 10) => 1,
            Some(b'e' | b'E') if digit_at(i + 1, 10) => 1,
            Some(b'e' | b'E')
                if matches!(bytes.get(i + 1), Some(b'+' | b'-')) && digit_at(i + 2, 10) =>
            {
                2
            }
            _ => return i,
        };
    }
}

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

fn is_write_mysql(statement: &str) -> bool {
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
const POSTGRES_READ_STARTS: &[&str] = &[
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

/// A token of a PostgreSQL statement that means something: no whitespace or
/// comment.
struct Part<'a> {
    kind: TokenKind,
    text: &'a str,
    /// How many parentheses it is in; a parenthesis itself is not in its own.
    depth: usize,
}

impl Part<'_> {
    /// Whether it is this word (in any case) or punctuation, and not a name in
    /// quotes or a string.
    fn is(&self, word: &str) -> bool {
        !matches!(self.kind, TokenKind::String | TokenKind::QuotedIdent)
            && self.text.eq_ignore_ascii_case(word)
    }

    fn is_any(&self, words: &[&str]) -> bool {
        words.iter().any(|w| self.is(w))
    }

    /// Whether it names `name` (in lower case), bare or in quotes.
    fn names(&self, name: &str) -> bool {
        self.is(name) || self.kind == TokenKind::QuotedIdent && self.text.trim_matches('"') == name
    }

    fn is_word(&self) -> bool {
        matches!(self.kind, TokenKind::Keyword | TokenKind::Word)
    }
}

fn parts(statement: &str) -> Vec<Part<'_>> {
    let mut depth = 0usize;
    tokenize(Dialect::Postgres, statement)
        .into_iter()
        .filter(|t| !matches!(t.kind, TokenKind::Whitespace | TokenKind::Comment))
        .map(|t| {
            let mut part = Part {
                kind: t.kind,
                text: &statement[t.range],
                depth,
            };
            if part.is("(") {
                depth += 1;
            } else if part.is(")") {
                depth = depth.saturating_sub(1);
                part.depth = depth;
            }
            part
        })
        .collect()
}

/// What is inside the parenthesis that opens at `open`.
fn group<'p, 'a>(parts: &'p [Part<'a>], open: usize) -> &'p [Part<'a>] {
    let inside = &parts[open + 1..];
    let end = inside
        .iter()
        .position(|p| p.depth <= parts[open].depth)
        .unwrap_or(inside.len());
    &inside[..end]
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

/// The parts of the statement outside any parentheses, and those of each
/// parenthesis without what is in the ones inside it. In one go: a statement can
/// have many of them, also in each other.
fn by_parenthesis<'p, 'a>(parts: &'p [Part<'a>]) -> Vec<Vec<&'p Part<'a>>> {
    let mut all = vec![Vec::new()];
    // The places in `all` of those around the next part.
    let mut around = vec![0];
    for part in parts {
        if part.is(")") && around.len() > 1 {
            around.pop();
        }
        all[around[around.len() - 1]].push(part);
        if part.is("(") {
            around.push(all.len());
            all.push(Vec::new());
        }
    }
    all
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

    #[test]
    fn line_breaks_become_spaces_where_that_changes_nothing() {
        for dialect in [Dialect::MySql, Dialect::Postgres] {
            let line = |text| on_one_line(dialect, "a = 1 ", text);
            assert_eq!(line("AND b = 2").as_deref(), Some("AND b = 2"));
            assert_eq!(line("\r\n").as_deref(), Some(""));
            assert_eq!(
                line("\nAND b = 'é'\r\n    AND c  = 3\n").as_deref(),
                Some("AND b = 'é' AND c  = 3")
            );
            assert_eq!(
                line("/* one\ntwo */\nAND b").as_deref(),
                Some("/* one two */ AND b")
            );
            // Nothing comes after this comment.
            assert_eq!(line("AND b\n-- c\n").as_deref(), Some("AND b -- c"));
        }
    }

    #[test]
    fn a_line_break_that_means_something_is_not_replaced() {
        for dialect in [Dialect::MySql, Dialect::Postgres] {
            assert_eq!(on_one_line(dialect, "", "a = 1 -- one\nAND b = 2"), None);
            assert_eq!(on_one_line(dialect, "", "a = 'x\ny'"), None);
            // What was there already opened the comment or the string.
            assert_eq!(on_one_line(dialect, "a = 1 -- ", "x\ny"), None);
            assert_eq!(on_one_line(dialect, "a = '", "x\ny"), None);
        }
        assert_eq!(on_one_line(Dialect::MySql, "", "a # one\nAND b"), None);
        assert!(on_one_line(Dialect::Postgres, "", "a # 1\nAND b").is_some());
        assert_eq!(on_one_line(Dialect::Postgres, "", "$$x\ny$$"), None);
    }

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
        let all = split_statements(sql).into_iter().map(|r| &sql[r]);
        all.filter(|s| is_write(s)).collect()
    }

    fn unbounded_writes(sql: &str) -> Vec<&str> {
        let all = split_statements(sql).into_iter().map(|r| &sql[r]);
        all.filter(|s| is_unbounded_write(Dialect::MySql, s))
            .collect()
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

    /// Waits for `read` for so long that only a slow computer needs it, unless
    /// each statement or parenthesis looks through all that follow it: then it
    /// is minutes.
    fn ends_in_time(what: &str, read: impl FnOnce() -> bool + Send + 'static) -> bool {
        let (done, wait) = std::sync::mpsc::channel();
        std::thread::spawn(move || done.send(read()));
        let limit = std::time::Duration::from_secs(20);
        wait.recv_timeout(limit)
            .unwrap_or_else(|e| panic!("{what}: {e}"))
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
    fn knows_which_scripts_change_tables() {
        for dialect in [Dialect::MySql, Dialect::Postgres] {
            let changes = |sql| super::changes_tables(dialect, sql);
            assert!(changes("SELECT 1; /* a */ create table t (a int)"));
            assert!(changes("ALTER TABLE t ADD b int"));
            assert!(!changes("SELECT 'DROP TABLE t'; INSERT INTO t VALUES (1)"));
        }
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

#[cfg(test)]
mod postgres_tests {
    use super::*;
    use Dialect::Postgres;
    use TokenKind::{Comment, Keyword, Number, Punct, QuotedIdent, String as Str, Word};

    /// The tokens of `sql` without whitespace.
    fn tokens(sql: &str) -> Vec<(TokenKind, &str)> {
        tokenize(Postgres, sql)
            .into_iter()
            .filter(|t| t.kind != TokenKind::Whitespace)
            .map(|t| (t.kind, &sql[t.range]))
            .collect()
    }

    #[test]
    fn dashes_start_a_comment_without_a_space() {
        assert_eq!(
            tokens("a --b\nc"),
            [(Word, "a"), (Comment, "--b"), (Word, "c")]
        );
        assert_eq!(tokens("1--2"), [(Number, "1"), (Comment, "--2")]);
        // PostgreSQL ends the comment at a carriage return as well.
        assert_eq!(tokens("--a\rb"), [(Comment, "--a"), (Word, "b")]);
    }

    #[test]
    fn hash_backtick_and_at_are_punctuation() {
        assert_eq!(
            tokens("a # `b` @c"),
            [
                (Word, "a"),
                (Punct, "#"),
                (Punct, "`"),
                (Word, "b"),
                (Punct, "`"),
                (Punct, "@"),
                (Word, "c"),
            ]
        );
    }

    #[test]
    fn block_comments_nest() {
        assert_eq!(
            tokens("/* a /* b */ c */ d"),
            [(Comment, "/* a /* b */ c */"), (Word, "d")]
        );
        assert_eq!(tokens("/*! a */ b"), [(Comment, "/*! a */"), (Word, "b")]);
    }

    #[test]
    fn only_a_doubled_quote_escapes_in_a_plain_string() {
        assert_eq!(tokens(r"'a\' b"), [(Str, r"'a\'"), (Word, "b")]);
        assert_eq!(tokens("'a''b' c"), [(Str, "'a''b'"), (Word, "c")]);
    }

    #[test]
    fn a_backslash_escapes_in_an_e_string() {
        assert_eq!(tokens(r"E'a\'b' c"), [(Str, r"E'a\'b'"), (Word, "c")]);
        assert_eq!(tokens(r"e'a''b\\' c"), [(Str, r"e'a''b\\'"), (Word, "c")]);
        // The word before the quote is not exactly E, or not directly before it.
        assert_eq!(
            tokens(r"te'a\' c"),
            [(Word, "te"), (Str, r"'a\'"), (Word, "c")]
        );
        assert_eq!(
            tokens(r"E 'a\' c"),
            [(Word, "E"), (Str, r"'a\'"), (Word, "c")]
        );
        // Older servers read a number and then an E string here.
        assert_eq!(tokens(r"1E'a\'b'"), [(Number, "1"), (Str, r"E'a\'b'")]);
    }

    #[test]
    fn an_e_string_goes_on_after_a_newline() {
        assert_eq!(
            tokens("E'a'\n  'b\\'c' d"),
            [(Str, "E'a'"), (Str, "'b\\'c'"), (Word, "d")]
        );
        assert_eq!(
            tokens("E'a' --x\n --y\n 'b\\'c'\n'd\\'e'"),
            [
                (Str, "E'a'"),
                (Comment, "--x"),
                (Comment, "--y"),
                (Str, "'b\\'c'"),
                (Str, "'d\\'e'"),
            ]
        );
        // Not without a newline, past a block comment, or past another token.
        for sql in [
            "E'a' 'b\\' c",
            "E'a' /*\n*/\n'b\\' c",
            "E'a'\n,'b\\' c",
            "'a'\n'b\\' c",
        ] {
            let tokens = tokens(sql);
            let end = &tokens[tokens.len() - 2..];
            assert_eq!(end, [(Str, "'b\\'"), (Word, "c")], "{sql:?}");
        }
    }

    #[test]
    fn double_quotes_name_things() {
        assert_eq!(
            tokens(r#""a""b\" c"#),
            [(QuotedIdent, r#""a""b\""#), (Word, "c")]
        );
        assert_eq!(
            tokens(r#"U&"a\" U&'b\'"#),
            [
                (Word, "U"),
                (Punct, "&"),
                (QuotedIdent, r#""a\""#),
                (Word, "U"),
                (Punct, "&"),
                (Str, r"'b\'"),
            ]
        );
    }

    #[test]
    fn dollar_quotes_hold_one_string() {
        assert_eq!(tokens("$$ ; ' $$ a"), [(Str, "$$ ; ' $$"), (Word, "a")]);
        assert_eq!(
            tokens("$a$ $$ ; $b$ $a$ b"),
            [(Str, "$a$ $$ ; $b$ $a$"), (Word, "b")]
        );
        assert_eq!(tokens("$é_1$ x $é_1$"), [(Str, "$é_1$ x $é_1$")]);
    }

    #[test]
    fn a_dollar_in_a_word_or_parameter_opens_nothing() {
        assert_eq!(tokens("a$b$c d"), [(Word, "a$b$c"), (Word, "d")]);
        assert_eq!(
            tokens("$1 $2"),
            [(Punct, "$"), (Number, "1"), (Punct, "$"), (Number, "2")]
        );
        assert_eq!(
            tokens("$1$x"),
            [(Punct, "$"), (Number, "1"), (Punct, "$"), (Word, "x")]
        );
    }

    #[test]
    fn a_number_ends_where_its_digits_do() {
        for n in ["1", "1.5", "1e10", "1.5E-3", "0xFF", "0b101", "1_000"] {
            assert_eq!(tokens(n), [(Number, n)]);
        }
        // Servers up to 14 accept a word directly after it.
        assert_eq!(tokens("1INTO"), [(Number, "1"), (Keyword, "INTO")]);
    }

    #[test]
    fn every_whitespace_character_separates() {
        assert_eq!(tokens("a\u{b}\u{c}b"), [(Word, "a"), (Word, "b")]);
    }

    #[test]
    fn has_keywords_of_its_own() {
        assert!(POSTGRES_KEYWORDS.windows(2).all(|w| w[0] < w[1]));
        for word in ["returning", "ILIKE", "serial", "select"] {
            assert_eq!(tokens(word), [(Keyword, word)]);
        }
        let mysql = tokenize(Dialect::MySql, "ILIKE");
        assert_eq!(mysql[0].kind, Word);
    }

    #[test]
    fn line_by_line_reads_like_the_whole_text() {
        let text = "a /* b /* c\n d */ e\n f */ g\n'x\\'\n h $t$ i\n $$ j\n $t$ E'k\\\n\\' l' m \"n\no\" p";
        let mut state = LexState::Normal;
        let mut by_line = Vec::new();
        for line in text.split('\n') {
            let (tokens, end) = tokenize_line(Postgres, line, state);
            by_line.extend(
                tokens
                    .into_iter()
                    .filter(|t| matches!(t.kind, Word | Keyword))
                    .map(|t| line[t.range].to_string()),
            );
            state = end;
        }
        assert_eq!(state, LexState::Normal);
        assert_eq!(by_line, ["a", "g", "h", "m", "p"]);
    }

    #[test]
    fn a_line_reports_what_it_leaves_open() {
        for (line, open) in [
            ("/* a", LexState::BlockComment),
            ("/* /* /* a */", LexState::NestedComment(2)),
            ("'a", LexState::Quoted(b'\'')),
            ("\"a", LexState::Quoted(b'"')),
            ("E'a", LexState::EscapeQuoted),
            ("$tag$ a", LexState::DollarQuoted("tag".into())),
            ("$$ a", LexState::DollarQuoted(String::new())),
            ("'a' $1 b$c$", LexState::Normal),
        ] {
            assert_eq!(
                tokenize_line(Postgres, line, LexState::Normal).1,
                open,
                "{line:?}"
            );
        }
    }

    fn statements(sql: &str) -> Vec<&str> {
        split_statements(Postgres, sql)
            .into_iter()
            .map(|r| &sql[r])
            .collect()
    }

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
