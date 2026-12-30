//! The statement around the caret as a list of words and signs, with its
//! parentheses. It has to make sense of what is not finished yet.

use std::ops::Range;

use crate::domain::Dialect;
use crate::domain::sql::{self, LexState, Token, TokenKind};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Word,
    /// An identifier in quotes.
    Quoted,
    /// A number or a string.
    Value,
    Sign,
    /// The caret, in place of the word that is being typed.
    Caret,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Tok<'a> {
    pub kind: Kind,
    pub text: &'a str,
}

impl Tok<'_> {
    pub fn is(&self, word: &str) -> bool {
        self.kind == Kind::Word && self.text.eq_ignore_ascii_case(word)
    }

    pub fn is_any(&self, words: &[&str]) -> bool {
        words.iter().any(|w| self.is(w))
    }

    pub fn is_sign(&self, sign: &str) -> bool {
        self.kind == Kind::Sign && self.text == sign
    }

    pub fn is_name(&self) -> bool {
        matches!(self.kind, Kind::Word | Kind::Quoted)
    }

    /// The name without its quotes.
    pub fn name(&self) -> String {
        match (self.kind, self.text.chars().next()) {
            (Kind::Quoted, Some(quote)) => {
                let inner = &self.text[1..];
                let inner = inner.strip_suffix(quote).unwrap_or(inner);
                inner.replace(&format!("{quote}{quote}"), &quote.to_string())
            }
            _ => self.text.to_string(),
        }
    }
}

/// The word at the caret.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Word {
    /// What a suggestion replaces: also the part behind the caret, and quotes.
    pub range: Range<usize>,
    /// The part before the caret, without a quote.
    pub typed: String,
    /// In quotes that were opened before it.
    pub quoted: bool,
}

/// What is inside a pair of parentheses, or the whole statement (the first).
#[derive(Clone, Copy, Debug)]
pub(super) struct Group {
    /// The `(`; `None` for the whole statement.
    pub open: Option<usize>,
    pub parent: usize,
}

pub(super) struct Statement<'a> {
    pub toks: Vec<Tok<'a>>,
    /// In the order of their `(`, so a parent comes before what is in it.
    pub groups: Vec<Group>,
    /// Per group its tokens, without what is in a group inside it: of that
    /// only the `(` is there.
    pub nodes: Vec<Vec<usize>>,
    /// The group that a `(` opens.
    pub opens: Vec<Option<usize>>,
    /// The group with the caret.
    pub caret_group: usize,
    pub word: Word,
    /// Keywords are written in lower case.
    pub lowercase: bool,
    /// A `(` comes directly after the word.
    pub before_paren: bool,
}

/// Functions with a `FROM` between their parentheses.
const TAKES_FROM: &[&str] = &[
    "EXTRACT",
    "SUBSTRING",
    "SUBSTR",
    "TRIM",
    "OVERLAY",
    "POSITION",
];

/// Words that end parentheses someone forgot to close.
const ENDS_GROUP: &[&str] = &[
    "WHERE", "GROUP", "HAVING", "ORDER", "LIMIT", "UNION", "JOIN", "VALUES", "SELECT", "SET",
];

const STARTS_STATEMENT: &[&str] = &[
    "SELECT", "INSERT", "UPDATE", "DELETE", "CREATE", "ALTER", "DROP", "TRUNCATE", "WITH", "SHOW",
    "EXPLAIN",
];

/// Reads the statement at the caret. `None` where nothing can be suggested:
/// in a string, a comment or a number.
pub(super) fn read(dialect: Dialect, text: &str, caret: usize) -> Option<Statement<'_>> {
    let head = text.get(..caret)?;
    let tail = &text[caret..];
    let (mut before, state) = sql::tokenize_line(dialect, head, LexState::Normal);
    let quote = match dialect {
        Dialect::MySql => b'`',
        Dialect::Postgres => b'"',
    };
    let word = match state {
        LexState::Normal => word_at(&mut before, head, tail)?,
        LexState::Quoted(q) if q == quote => quoted_word(&mut before, head, tail, q as char)?,
        _ => return None,
    };
    let rest = &text[word.range.end..];
    let (after, _) = sql::tokenize_line(dialect, rest, LexState::Normal);

    let lowercase = before
        .iter()
        .enumerate()
        .rev()
        .filter(|(_, t)| matches!(t.kind, TokenKind::Keyword | TokenKind::Word))
        .filter(|(i, _)| *i == 0 || &head[before[i - 1].range.clone()] != ".")
        .map(|(_, t)| &head[t.range.clone()])
        .find(|w| dialect.is_reserved(w))
        .is_some_and(|w| !w.contains(|c: char| c.is_ascii_uppercase()));
    let before_paren = rest.starts_with('(');

    let mut toks = last_statement(&before, head);
    let caret_at = toks.len();
    toks.push(Tok {
        kind: Kind::Caret,
        text: "",
    });
    first_statement(&after, rest, &mut toks);
    let mut statement = Statement {
        opens: vec![None; toks.len()],
        toks,
        groups: vec![Group {
            open: None,
            parent: 0,
        }],
        nodes: vec![Vec::new()],
        caret_group: 0,
        word,
        lowercase,
        before_paren,
    };
    statement.pair(caret_at);
    Some(statement)
}

fn is_word_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '$' || !c.is_ascii()
}

/// Takes the word that touches the caret off `before`.
fn word_at(before: &mut Vec<Token>, head: &str, tail: &str) -> Option<Word> {
    let caret = head.len();
    let nothing = Word {
        range: caret..caret,
        typed: String::new(),
        quoted: false,
    };
    let Some(last) = before.last() else {
        return Some(nothing);
    };
    let text = &head[last.range.clone()];
    match last.kind {
        TokenKind::Keyword | TokenKind::Word => {
            let word = Word {
                range: last.range.start
                    ..caret + tail.find(|c| !is_word_char(c)).unwrap_or(tail.len()),
                typed: text.to_string(),
                quoted: false,
            };
            before.pop();
            (!text.contains('@')).then_some(word)
        }
        // These end where the line ends, so the caret is still in it.
        TokenKind::Comment if !text.starts_with("/*") => None,
        TokenKind::String | TokenKind::QuotedIdent | TokenKind::Number => None,
        _ => Some(nothing),
    }
}

fn quoted_word(before: &mut Vec<Token>, head: &str, tail: &str, quote: char) -> Option<Word> {
    let open = before.pop()?.range.start;
    let typed = head.get(open + 1..)?;
    if typed.contains('\n') {
        // Far more likely a quote that somebody forgot to close.
        return None;
    }
    let line = tail.lines().next().unwrap_or("");
    // An odd number of quotes: one of them closes ours.
    let behind = if line.matches(quote).count() % 2 == 1 {
        line.find(quote).map_or(0, |at| at + 1)
    } else {
        line.find(|c| !is_word_char(c)).unwrap_or(line.len())
    };
    Some(Word {
        range: open..head.len() + behind,
        typed: typed.replace(&format!("{quote}{quote}"), &quote.to_string()),
        quoted: true,
    })
}

/// Turns the tokens that mean something into words and signs, and says for
/// each whether a blank line comes before it.
fn meaningful<'a>(tokens: &[Token], text: &'a str) -> Vec<(Tok<'a>, bool)> {
    let mut out = Vec::new();
    let mut blank = false;
    for t in tokens {
        let text = &text[t.range.clone()];
        let kind = match t.kind {
            TokenKind::Whitespace => {
                blank |= text.matches('\n').count() > 1;
                continue;
            }
            TokenKind::Comment => continue,
            TokenKind::String | TokenKind::Number => Kind::Value,
            TokenKind::QuotedIdent => Kind::Quoted,
            TokenKind::Keyword | TokenKind::Word => Kind::Word,
            TokenKind::Semicolon | TokenKind::Punct => Kind::Sign,
        };
        out.push((Tok { kind, text }, std::mem::take(&mut blank)));
    }
    out
}

/// Whether a new statement starts here although there is no `;` before it.
fn starts_new(list: &[(Tok<'_>, bool)], at: usize) -> bool {
    let (tok, blank) = list[at];
    let goes_on = |t: &Tok<'_>| {
        t.is_any(&[
            "UNION",
            "ALL",
            "EXCEPT",
            "INTERSECT",
            "DISTINCT",
            "AS",
            "EXPLAIN",
            "ANALYZE",
        ]) || t.is_sign("(")
            || t.is_sign(")")
    };
    blank && tok.is_any(STARTS_STATEMENT) && at.checked_sub(1).is_none_or(|i| !goes_on(&list[i].0))
}

fn last_statement<'a>(tokens: &[Token], text: &'a str) -> Vec<Tok<'a>> {
    let from = tokens
        .iter()
        .rposition(|t| t.kind == TokenKind::Semicolon)
        .map_or(0, |i| i + 1);
    let list = meaningful(&tokens[from..], text);
    let start = (0..list.len())
        .rev()
        .find(|i| starts_new(&list, *i))
        .unwrap_or(0);
    list[start..].iter().map(|(t, _)| *t).collect()
}

fn first_statement<'a>(tokens: &[Token], text: &'a str, out: &mut Vec<Tok<'a>>) {
    let to = tokens
        .iter()
        .position(|t| t.kind == TokenKind::Semicolon)
        .unwrap_or(tokens.len());
    let list = meaningful(&tokens[..to], text);
    let end = (0..list.len())
        .find(|i| starts_new(&list, *i))
        .unwrap_or(list.len());
    out.extend(list[..end].iter().map(|(t, _)| *t));
}

impl<'a> Statement<'a> {
    /// Finds the groups. A `(` without its `)` ends where a next part of the
    /// query starts, so that `SELECT count(| FROM orders` still has a table.
    fn pair(&mut self, caret: usize) {
        let mut closed = vec![false; self.toks.len()];
        let mut open = Vec::new();
        for (i, t) in self.toks.iter().enumerate() {
            if t.is_sign("(") {
                open.push(i);
            } else if t.is_sign(")")
                && let Some(at) = open.pop()
            {
                closed[at] = true;
            }
        }

        let mut group = 0;
        for i in 0..self.toks.len() {
            let t = self.toks[i];
            while let Some(at) = self.groups[group].open
                && at + 1 < i
                && self.ends_here(at, closed[at], &t)
            {
                group = self.groups[group].parent;
            }
            if t.is_sign(")") {
                group = self.groups[group].parent;
                continue;
            }
            self.nodes[group].push(i);
            if i == caret {
                self.caret_group = group;
            }
            if t.is_sign("(") {
                self.groups.push(Group {
                    open: Some(i),
                    parent: group,
                });
                self.nodes.push(Vec::new());
                group = self.groups.len() - 1;
                self.opens[i] = Some(group);
            }
        }
    }

    fn ends_here(&self, open: usize, closed: bool, t: &Tok<'_>) -> bool {
        if self.starts_query(open + 1) {
            return false;
        }
        if t.is("FROM") {
            let callee = open.checked_sub(1).map(|i| self.toks[i]);
            return !callee.is_some_and(|c| c.is_any(TAKES_FROM));
        }
        !closed && t.is_any(ENDS_GROUP)
    }

    /// Whether a query starts at this token, maybe in parentheses.
    pub fn starts_query(&self, at: usize) -> bool {
        self.toks[at..]
            .iter()
            .find(|t| t.kind != Kind::Caret && !t.is_sign("("))
            .is_some_and(|t| t.is_any(&["SELECT", "WITH", "VALUES"]))
    }

    pub fn tok(&self, group: usize, node: usize) -> Option<&Tok<'a>> {
        self.nodes[group].get(node).map(|i| &self.toks[*i])
    }

    /// The group that this node opens.
    pub fn group_at(&self, group: usize, node: usize) -> Option<usize> {
        self.nodes[group].get(node).and_then(|i| self.opens[*i])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read_at(dialect: Dialect, marked: &str) -> Option<(Word, String)> {
        let caret = marked.find('|').unwrap();
        let text = marked.replacen('|', "", 1);
        let statement = read(dialect, &text, caret)?;
        fn show(s: &Statement<'_>, group: usize, out: &mut String) {
            for (n, i) in s.nodes[group].iter().enumerate() {
                if n > 0 {
                    out.push(' ');
                }
                if s.toks[*i].kind == Kind::Caret {
                    out.push('|');
                }
                out.push_str(s.toks[*i].text);
                if let Some(g) = s.opens[*i] {
                    show(s, g, out);
                    out.push(')');
                }
            }
        }
        let mut out = String::new();
        show(&statement, 0, &mut out);
        Some((statement.word, out))
    }

    fn statement(marked: &str) -> String {
        read_at(Dialect::MySql, marked).unwrap().1
    }

    #[test]
    fn takes_the_word_at_the_caret() {
        let word = |dialect, marked: &str| {
            read_at(dialect, marked).map(|(w, _)| (w.typed, w.range, w.quoted))
        };
        let my = |marked| word(Dialect::MySql, marked);
        assert_eq!(my("SELECT cu|st FROM a"), Some(("cu".into(), 7..11, false)));
        assert_eq!(my("SELECT | FROM a"), Some(("".into(), 7..7, false)));
        assert_eq!(my("SELECT |cust"), Some(("".into(), 7..7, false)));
        assert_eq!(my("SELECT `cu|"), Some(("cu".into(), 7..10, true)));
        assert_eq!(my("SELECT `cu|st`, 1"), Some(("cu".into(), 7..13, true)));
        assert_eq!(my("SELECT `a| b` x"), Some(("a".into(), 7..12, true)));
        assert_eq!(my("SELECT `| FROM `a`"), Some(("".into(), 7..8, true)));
        let pg = |marked| word(Dialect::Postgres, marked);
        assert_eq!(pg("SELECT \"cu|"), Some(("cu".into(), 7..10, true)));
    }

    #[test]
    fn nothing_in_strings_comments_and_numbers() {
        for text in [
            "'a|", "'a|'", "-- a|", "/* a| */", "12|", "@a|", "'a'|", "`a`|", "\"a|",
        ] {
            assert!(read_at(Dialect::MySql, text).is_none(), "{text}");
        }
        for text in ["$$ a|", "$x$ a| $x$", "E'a|"] {
            assert!(read_at(Dialect::Postgres, text).is_none(), "{text}");
        }
        assert!(read_at(Dialect::MySql, "/* a */|").is_some());
        assert!(read_at(Dialect::MySql, "-- a\n|").is_some());
    }

    #[test]
    fn takes_only_the_statement_at_the_caret() {
        assert_eq!(statement("SELECT 1; SELECT |; SELECT 3"), "SELECT |");
        // Without a `;`, a blank line will do.
        assert_eq!(statement("SELECT 1\n\nSELECT | \n\nUPDATE a"), "SELECT |");
        assert_eq!(
            statement("SELECT 1\nUNION\n\nSELECT |"),
            "SELECT 1 UNION SELECT |"
        );
        assert_eq!(statement("SELECT a,\n\n| FROM b"), "SELECT a , | FROM b");
    }

    #[test]
    fn closes_what_was_left_open() {
        assert_eq!(
            statement("SELECT count(| FROM a WHERE b IN (1)"),
            "SELECT count (|) FROM a WHERE b IN (1)"
        );
        assert_eq!(
            statement("SELECT * FROM (SELECT count(| FROM a) b"),
            "SELECT * FROM (SELECT count (|) FROM a) b"
        );
        assert_eq!(
            statement("SELECT a WHERE (b = | ORDER BY c"),
            "SELECT a WHERE (b = |) ORDER BY c"
        );
        assert_eq!(
            statement("SELECT EXTRACT(year FROM |) FROM a"),
            "SELECT EXTRACT (year FROM |) FROM a"
        );
        assert_eq!(
            statement("SELECT sum(a) OVER (ORDER BY |) FROM a"),
            "SELECT sum (a) OVER (ORDER BY |) FROM a"
        );
        assert_eq!(statement("SELECT ) | ("), "SELECT | ()");
    }
}
