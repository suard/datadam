//! The words and signs of one statement, for what looks at its form.

use super::{Dialect, TokenKind, tokenize};

/// A token of a PostgreSQL statement that means something: no whitespace or
/// comment.
pub(super) struct Part<'a> {
    pub(super) kind: TokenKind,
    pub(super) text: &'a str,
    /// How many parentheses it is in; a parenthesis itself is not in its own.
    pub(super) depth: usize,
}

impl Part<'_> {
    /// Whether it is this word (in any case) or punctuation, and not a name in
    /// quotes or a string.
    pub(super) fn is(&self, word: &str) -> bool {
        !matches!(self.kind, TokenKind::String | TokenKind::QuotedIdent)
            && self.text.eq_ignore_ascii_case(word)
    }

    pub(super) fn is_any(&self, words: &[&str]) -> bool {
        words.iter().any(|w| self.is(w))
    }

    /// Whether it names `name` (in lower case), bare or in quotes.
    pub(super) fn names(&self, name: &str) -> bool {
        self.is(name) || self.kind == TokenKind::QuotedIdent && self.text.trim_matches('"') == name
    }

    pub(super) fn is_word(&self) -> bool {
        matches!(self.kind, TokenKind::Keyword | TokenKind::Word)
    }
}

pub(super) fn parts(statement: &str) -> Vec<Part<'_>> {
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
pub(super) fn group<'p, 'a>(parts: &'p [Part<'a>], open: usize) -> &'p [Part<'a>] {
    let inside = &parts[open + 1..];
    let end = inside
        .iter()
        .position(|p| p.depth <= parts[open].depth)
        .unwrap_or(inside.len());
    &inside[..end]
}

/// The parts of the statement outside any parentheses, and those of each
/// parenthesis without what is in the ones inside it. In one go: a statement can
/// have many of them, also in each other.
pub(super) fn by_parenthesis<'p, 'a>(parts: &'p [Part<'a>]) -> Vec<Vec<&'p Part<'a>>> {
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

/// The words of `statement` outside any parentheses, upper-cased. Strings,
/// quoted identifiers, comments and numbers are left out.
pub(super) fn top_level_words(dialect: Dialect, statement: &str) -> Vec<String> {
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
