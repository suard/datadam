//! The reading that makes tokens of the whole text, to compare [`read`] with.

use super::*;
use crate::domain::sql;

/// Reads the statement at the caret as [`read`] does, from the tokens of the whole
/// text.
fn read_whole(dialect: Dialect, text: &str, caret: usize) -> Option<Statement<'_>> {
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

/// Every string in the tests of the suggestions, without the `|` of the caret.
fn texts_of_the_other_tests() -> Vec<String> {
    let mut texts = Vec::new();
    let mut code = include_str!("../tests.rs").chars().peekable();
    while let Some(c) = code.next() {
        match c {
            '/' if code.peek() == Some(&'/') => {
                code.find(|c| *c == '\n');
            }
            '"' => {
                let mut text = String::new();
                while let Some(c) = code.next().filter(|c| *c != '"') {
                    match c {
                        '\\' => match code.next() {
                            // The string goes on in the next line.
                            Some('\n') => while code.next_if(|c| c.is_whitespace()).is_some() {},
                            Some('n') => text.push('\n'),
                            Some(c) => text.push(c),
                            None => {}
                        },
                        '|' => {}
                        c => text.push(c),
                    }
                }
                texts.push(text);
            }
            _ => {}
        }
    }
    texts
}

const SCRIPTS: &[&str] = &[
    // A `;` where it ends nothing.
    "select 1; SELECT ';', a FROM b; UPDATE c SET d = ';x' WHERE e",
    "select 1; SELECT `a;b`, \"c;d\" FROM `e;` f; delete from g",
    "SELECT 1; -- a; b\nselect 2 # c; 'd\n; SELECT /* e; ' */ 3 --f; g\n, 4;x",
    "select a; /* b; /* c; */ d; */ SELECT e; /*/ f; */ select g",
    "SELECT $$ a; ' $$, b; select $c$ d; $$ e; $C$ f $c$ g; SELECT $1, h$i$ ; j$i$",
    "CREATE FUNCTION a() RETURNS int LANGUAGE plpgsql AS $x$\nBEGIN\n  SELECT 1;\n\n\
     SELECT 2;\nEND;\n$x$; select b",
    "CREATE PROCEDURE a() BEGIN SELECT 1; IF b THEN update c set d = 1; END IF; END; SELECT e",
    // Escaped quotes.
    "SELECT 'a\\'; b', c; select 'd''; e' f; SELECT \"g\"\"; h\\\"; i\" j; k `l``; m` n",
    "SELECT E'a\\'; b' c; select e'd'\n '\\'; e' f; SELECT E'g' '\\'; h; i'; j",
    "SELECT E'a'; 'b\\'; c'; select E'd' -- e\n'\\'; f' g",
    // Not closed.
    "SELECT a; select 'b; c\n\nSELECT d; e",
    "SELECT a; select \"b; c\n\nSELECT d; e",
    "SELECT a; select `b; c\n\nSELECT d; e",
    "SELECT a; select E'b\\'; c\n\nSELECT d; e",
    "SELECT a; select $b$ c; $$ d\n\nSELECT e; f",
    "SELECT a; select /* b; c\n\nSELECT d; e",
    "SELECT a; select /* b /* c */ ; d\n\nSELECT e; f",
    // Without a `;`.
    "SELECT a\n\nselect b FROM c\n\n -- d\nUPDATE e\n\nUNION\n\nSELECT f (\n\nSELECT g\n\nselect",
    "\n\nSELECT a;\n\n\nselect b\n\n/* c */ insert into d\n \t\n(select e)\n\nselect\n\nselect",
    // The last reserved word is further back, or after a dot.
    "SELECT 1; a b; c.select; d. SELECT; 'from'; `from`; -- from\n e; .f; 1.from; g .where; h",
    "select 1; a b; c.SELECT; ; ;; d FROM.e; @from; x@from; from$; é from; é; FROM; f",
    "a; b c; d.select; (e; f); ((g), h; i)); j",
    "SELECT 1;\r\n\r\nselect a\r\n\r\nSELECT b\r\r--c\rselect d;\u{b}e\u{c}f; 1.5e3x; 0x1F; 'é;' ü",
];

#[test]
fn a_long_script_gives_the_same_suggestions() {
    let others = texts_of_the_other_tests();
    let with_caret = include_str!("../tests.rs").matches("|\"").count();
    assert!(others.len() > with_caret && with_caret > 100);
    let mut states = Vec::new();
    for text in others
        .iter()
        .map(String::as_str)
        .chain(SCRIPTS.iter().copied())
    {
        for dialect in [Dialect::MySql, Dialect::Postgres] {
            for caret in 0..=text.len() + 1 {
                let found = read(dialect, text, caret);
                let expected = read_whole(dialect, text, caret);
                assert_eq!(found, expected, "{dialect:?} at {caret} of {text:?}");
                if let Some(head) = text.get(..caret) {
                    let state = sql::tokenize_line(dialect, head, LexState::Normal).1;
                    if !states.contains(&(dialect, state.clone())) {
                        states.push((dialect, state));
                    }
                }
            }
        }
    }
    // The caret was in everything that a statement can be cut off in.
    let (my, pg) = (Dialect::MySql, Dialect::Postgres);
    for state in [
        (my, LexState::Normal),
        (my, LexState::BlockComment),
        (my, LexState::Quoted(b'\'')),
        (my, LexState::Quoted(b'"')),
        (my, LexState::Quoted(b'`')),
        (pg, LexState::Normal),
        (pg, LexState::BlockComment),
        (pg, LexState::NestedComment(2)),
        (pg, LexState::Quoted(b'\'')),
        (pg, LexState::Quoted(b'"')),
        (pg, LexState::EscapeQuoted),
        (pg, LexState::DollarQuoted(String::new())),
        (pg, LexState::DollarQuoted("c".into())),
    ] {
        assert!(states.contains(&state), "{state:?}");
    }
}
