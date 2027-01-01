//! Reads one token after the other. Tested in `tokens`.

use super::{Dialect, LexState, Token, TokenKind};

/// Reads tokens one by one. A keyword comes as a [`TokenKind::Word`]: looking
/// every word up takes longer than everything else.
pub(crate) struct Lexer<'a> {
    dialect: Dialect,
    text: &'a str,
    at: usize,
    pub(super) state: LexState,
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
