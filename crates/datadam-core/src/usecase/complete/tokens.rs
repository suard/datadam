//! The statement around the caret as a list of words and signs, with its
//! parentheses. It has to make sense of what is not finished yet.

use std::ops::Range;

use crate::domain::Dialect;
use crate::domain::sql::{LexState, Lexer, Token, TokenKind};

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

impl<'a> Tok<'a> {
    /// `None` for what means nothing.
    fn of(token: &Token, text: &'a str) -> Option<Self> {
        let kind = match token.kind {
            TokenKind::Whitespace | TokenKind::Comment => return None,
            TokenKind::String | TokenKind::Number => Kind::Value,
            TokenKind::QuotedIdent => Kind::Quoted,
            // The lexer gives no keywords.
            TokenKind::Keyword | TokenKind::Word => Kind::Word,
            TokenKind::Semicolon | TokenKind::Punct => Kind::Sign,
        };
        let text = &text[token.range.clone()];
        Some(Self { kind, text })
    }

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
#[derive(Clone, Debug)]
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

#[derive(Debug)]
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

/// After these a blank line does not end the statement.
const GOES_ON: &[&str] = &[
    "UNION",
    "ALL",
    "EXCEPT",
    "INTERSECT",
    "DISTINCT",
    "AS",
    "EXPLAIN",
    "ANALYZE",
];

const STARTS_STATEMENT: &[&str] = &[
    "SELECT", "INSERT", "UPDATE", "DELETE", "CREATE", "ALTER", "DROP", "TRUNCATE", "WITH", "SHOW",
    "EXPLAIN",
];

/// Reads the statement at the caret. `None` where nothing can be suggested:
/// in a string, a comment or a number.
///
/// This runs on every key, also in a script of megabytes. Whether the caret is
/// in a string shows only from the start of the text, so all of it up to the
/// caret is read, and then the statement at the caret again for its tokens. Of the
/// other statements only the places of their words are kept: the last reserved word
/// says whether keywords are in lower case, and can be far back.
pub(super) fn read(dialect: Dialect, text: &str, caret: usize) -> Option<Statement<'_>> {
    #[cfg(any(test, feature = "test-support"))]
    crate::testing::count_reading();
    let head = text.get(..caret)?;
    let tail = &text[caret..];
    let Before {
        start,
        words,
        last,
        state,
    } = Before::read(dialect, head);
    let quote = match dialect {
        Dialect::MySql => b'`',
        Dialect::Postgres => b'"',
    };
    let word = match state {
        LexState::Normal => word_at(last.as_ref(), head, tail)?,
        LexState::Quoted(q) if q == quote => quoted_word(&last?, head, tail, q as char)?,
        _ => return None,
    };
    let rest = &text[word.range.end..];

    let lowercase = words
        .iter()
        .rev()
        .filter(|w| w.start < word.range.start)
        .map(|w| &head[w.clone()])
        .find(|w| dialect.is_reserved(w))
        .is_some_and(|w| !w.contains(|c: char| c.is_ascii_uppercase()));

    // Up to the caret and not to the word: `a--` would end with a comment, and in
    // `a--b` there is none.
    let before = &head[start..];
    let mut toks: Vec<Tok<'_>> = Lexer::new(dialect, before)
        .take_while(|t| start + t.range.start < word.range.start)
        .filter_map(|t| Tok::of(&t, before))
        .collect();
    let caret_at = toks.len();
    toks.push(Tok {
        kind: Kind::Caret,
        text: "",
    });
    first_statement(dialect, rest, &mut toks);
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
        before_paren: rest.starts_with('('),
    };
    statement.pair(caret_at);
    Some(statement)
}

fn is_word_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '$' || !c.is_ascii()
}

/// The word that touches the caret, if `last` is one: the token before the caret.
fn word_at(last: Option<&Token>, head: &str, tail: &str) -> Option<Word> {
    let caret = head.len();
    let nothing = Word {
        range: caret..caret,
        typed: String::new(),
        quoted: false,
    };
    let Some(last) = last else {
        return Some(nothing);
    };
    let text = &head[last.range.clone()];
    match last.kind {
        TokenKind::Word => {
            let word = Word {
                range: last.range.start
                    ..caret + tail.find(|c| !is_word_char(c)).unwrap_or(tail.len()),
                typed: text.to_string(),
                quoted: false,
            };
            (!text.contains('@')).then_some(word)
        }
        // These end where the line ends, so the caret is still in it.
        TokenKind::Comment if !text.starts_with("/*") => None,
        TokenKind::String | TokenKind::QuotedIdent | TokenKind::Number => None,
        _ => Some(nothing),
    }
}

fn quoted_word(last: &Token, head: &str, tail: &str, quote: char) -> Option<Word> {
    let open = last.range.start;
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

fn is_blank_line(token: &Token, text: &str) -> bool {
    let newlines = |t: &str| t.bytes().filter(|b| *b == b'\n').count();
    token.kind == TokenKind::Whitespace
        && token.range.len() > 1
        && newlines(&text[token.range.clone()]) > 1
}

/// Whether a new statement starts here, after a blank line, although there is no
/// `;` before it. `previous` is what comes before the blank line.
fn starts_new(tok: &Tok<'_>, previous: Option<&Tok<'_>>) -> bool {
    let goes_on = |t: &Tok<'_>| t.is_any(GOES_ON) || t.is_sign("(") || t.is_sign(")");
    tok.is_any(STARTS_STATEMENT) && !previous.is_some_and(goes_on)
}

/// What the text before the caret says about the statement there.
struct Before {
    /// Where that statement starts.
    start: usize,
    /// The words of all statements, but not the `b` of `a.b`.
    words: Vec<Range<usize>>,
    last: Option<Token>,
    state: LexState,
}

impl Before {
    fn read(dialect: Dialect, head: &str) -> Self {
        let mut lexer = Lexer::new(dialect, head);
        // At the first token that means something: comments before it can be long.
        let mut start = head.len();
        let mut words = Vec::new();
        let mut last: Option<Token> = None;
        // The last one that means something, in this statement.
        let mut previous: Option<Token> = None;
        let mut blank = false;
        let mut starts_at = None;
        for token in &mut lexer {
            // Not before there is more: it can be the word that is being typed.
            start = starts_at.take().unwrap_or(start);
            match token.kind {
                TokenKind::Whitespace => blank |= is_blank_line(&token, head),
                TokenKind::Comment => {}
                TokenKind::Semicolon => {
                    start = head.len();
                    previous = None;
                }
                kind => {
                    let after_dot = |t: &Token| {
                        t.kind == TokenKind::Punct && head[t.range.start..].starts_with('.')
                    };
                    if kind == TokenKind::Word && !last.as_ref().is_some_and(after_dot) {
                        words.push(token.range.clone());
                    }
                    if previous.is_none() {
                        start = token.range.start;
                    }
                    if std::mem::take(&mut blank)
                        && let Some(tok) = Tok::of(&token, head)
                        && starts_new(&tok, previous.and_then(|t| Tok::of(&t, head)).as_ref())
                    {
                        starts_at = Some(token.range.start);
                    }
                    previous = Some(token.clone());
                }
            }
            last = Some(token);
        }
        Self {
            start,
            words,
            last,
            state: lexer.into_state(),
        }
    }
}

/// Adds the tokens of `text` up to where the first statement ends.
fn first_statement<'a>(dialect: Dialect, text: &'a str, toks: &mut Vec<Tok<'a>>) {
    let from = toks.len();
    let mut blank = false;
    for token in Lexer::new(dialect, text) {
        if token.kind == TokenKind::Semicolon {
            return;
        }
        blank |= is_blank_line(&token, text);
        if let Some(tok) = Tok::of(&token, text) {
            if std::mem::take(&mut blank) && starts_new(&tok, toks[from..].last()) {
                return;
            }
            toks.push(tok);
        }
    }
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

    /// The statement at the caret for MySQL and for PostgreSQL.
    #[test]
    fn finds_the_statement_in_a_script() {
        let both = |statement| [Some(statement); 2];
        for (script, expected) in [
            // A `;` where it ends nothing.
            (
                "select 1; SELECT ';', a| FROM b; UPDATE c SET d = 1",
                both("SELECT ';' , | FROM b"),
            ),
            (
                "SELECT `a;b`, \"c;d\" FROM `e;` f|; delete from g",
                [Some("SELECT `a;b` , \"c;d\" FROM `e;` |"), Some("` |")],
            ),
            (
                "SELECT 1; -- a; b\nselect 2 # c; 'd\n, |; e",
                [Some("select 2 , |"), None],
            ),
            (
                "select a; /* b; /* c; */ d; */ SELECT e|; /*/ f; */ select g",
                [Some("* / SELECT |"), Some("SELECT |")],
            ),
            ("select a; SELECT e; /*/ f; */ select g|", both("select |")),
            (
                "SELECT $$ a; ' $$, b|; select c",
                [None, Some("SELECT $$ a; ' $$ , |")],
            ),
            (
                "select $c$ d; $$ e; $C$ f $c$ g|; SELECT $1",
                [
                    Some("$ C$ f $ c$ |"),
                    Some("select $c$ d; $$ e; $C$ f $c$ |"),
                ],
            ),
            (
                "CREATE FUNCTION a() AS $x$\n  SELECT 1;\n\nEND;\n$x$ |; select b",
                [
                    Some("$ x$ |"),
                    Some("CREATE FUNCTION a () AS $x$\n  SELECT 1;\n\nEND;\n$x$ |"),
                ],
            ),
            (
                "CREATE PROCEDURE a() BEGIN SELECT 1; IF b THEN update c| set d = 1; END IF; END",
                both("IF b THEN update | set d = 1"),
            ),
            // Escaped quotes.
            (
                "SELECT 'a\\'; b', c|; select d",
                [Some("SELECT 'a\\'; b' , |"), None],
            ),
            (
                "SELECT a; select 'd''; e' f|; SELECT g",
                both("select 'd''; e' |"),
            ),
            (
                "SELECT \"g\"\"; h\\\"; i\" j|; k",
                [Some("SELECT \"g\"\"; h\\\"; i\" |"), Some("i |")],
            ),
            (
                "SELECT k `l``; m` n|; a",
                [Some("SELECT k `l``; m` |"), Some("m ` |")],
            ),
            (
                "SELECT E'a\\'; b' c|; select d",
                [Some("SELECT E 'a\\'; b' |"), Some("SELECT E'a\\'; b' |")],
            ),
            (
                "select E'd' -- e\n'\\'; f' g|",
                [
                    Some("select E 'd' '\\'; f' |"),
                    Some("select E'd' '\\'; f' |"),
                ],
            ),
            ("SELECT E'g' '\\'; h; i'; j|", [Some("|"), None]),
            // Not closed.
            ("SELECT a|; select 'b; c\n\nSELECT d", both("SELECT |")),
            ("SELECT a; select 'b; c\n\nSELECT d; e|", [None; 2]),
            ("SELECT a; select \"b; c\n\nSELECT d; e|", [None; 2]),
            ("SELECT a; select `b; c\n\nSELECT d; e|", [None, Some("|")]),
            ("SELECT a; select E'b\\'; c\n\nSELECT d; e|", [None; 2]),
            ("SELECT a; select $b$ c; $$ d; e|", [Some("|"), None]),
            ("SELECT a; select /* b; c\n\nSELECT d; e|", [None; 2]),
            ("SELECT a; select /* b /* c */ ; d; e|", [Some("|"), None]),
            // Without a `;`.
            (
                "SELECT a\n\nselect b FROM c|\n\n -- d\nUPDATE e",
                both("select b FROM |"),
            ),
            (
                "SELECT a\n\n -- d\nUPDATE e|\n\nUNION\n\nSELECT f (\n\nSELECT g\n\nselect",
                both("UPDATE | UNION SELECT f (SELECT g)"),
            ),
            (
                "select b\n\n/* c */ insert into d|\n \t\n(select e)\n\nselect\n\nselect",
                both("insert into | (select e) select"),
            ),
            ("(select e)\n\nselect\n\nselect |", both("select |")),
            // Other white space and signs.
            (
                "SELECT a\r\n\r\nSELECT b|\r\r--c\rselect d;\u{b}e",
                [Some("SELECT | - - c select d"), Some("SELECT | select d")],
            ),
            ("a; (e; f); ((g), h|; i)); j", both("((g) , |)")),
            ("SELECT 0x1F; 'é;' ü|", both("'é;' |")),
        ] {
            let found = [Dialect::MySql, Dialect::Postgres].map(|d| read_at(d, script));
            let found = found.map(|f| f.map(|(_, statement)| statement));
            assert_eq!(
                found.each_ref().map(Option::as_deref),
                expected,
                "{script:?}"
            );
        }
    }

    /// Whether keywords are in lower case, for MySQL and for PostgreSQL.
    #[test]
    fn the_last_reserved_word_can_be_in_an_earlier_statement() {
        for (script, expected) in [
            ("SELECT 1; a b; c.select; |", [false; 2]),
            ("select 1; c.SELECT; ; ;; d|", [true; 2]),
            ("select 1; d FROM.e; f|", [false; 2]),
            ("SELECT 1; 'from'; -- from\n e|; from", [false; 2]),
            ("SELECT 1; `from`; e|", [false, true]),
            ("SELECT 1; 1.from; g |", [false, true]),
            ("SELECT 1; @from; x@from; from$; é from; é|", [true; 2]),
        ] {
            let caret = script.find('|').unwrap();
            let text = script.replacen('|', "", 1);
            let found = [Dialect::MySql, Dialect::Postgres]
                .map(|dialect| read(dialect, &text, caret).unwrap().lowercase);
            assert_eq!(found, expected, "{script:?}");
        }
    }
}
