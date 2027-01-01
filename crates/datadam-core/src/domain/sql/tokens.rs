//! The tokens of a text, as a whole or line by line.

use std::ops::Range;

use super::Dialect;
use super::keywords::is_keyword;
use super::lexer::Lexer;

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

    fn tokenize_line(line: &str, state: LexState) -> (Vec<Token>, LexState) {
        super::tokenize_line(Dialect::MySql, line, state)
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
    use crate::domain::sql::keywords::POSTGRES_KEYWORDS;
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
}
