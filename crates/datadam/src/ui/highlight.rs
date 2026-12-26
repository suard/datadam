//! SQL syntax highlighting for iced's `text_editor`.

use std::ops::Range;

use iced::advanced::text::highlighter::{self, Highlighter};
use iced::{Color, Font, Theme, color};

use datadam_core::domain::Dialect;
use datadam_core::domain::sql::{LexState, TokenKind, tokenize_line};

/// Line-by-line highlighter on top of [`datadam_core::domain::sql`]'s tokenizer. It remembers
/// the lexer state at the start of every line, so block comments and strings
/// that span lines are colored correctly.
pub struct SqlHighlighter {
    dialect: Dialect,
    /// `line_states[i]` is the lexer state at the start of line `i`.
    line_states: Vec<LexState>,
    current_line: usize,
}

impl Highlighter for SqlHighlighter {
    type Settings = Dialect;
    type Highlight = TokenKind;
    type Iterator<'a> = std::vec::IntoIter<(Range<usize>, TokenKind)>;

    fn new(dialect: &Self::Settings) -> Self {
        Self {
            dialect: *dialect,
            line_states: vec![LexState::Normal],
            current_line: 0,
        }
    }

    fn update(&mut self, dialect: &Self::Settings) {
        self.dialect = *dialect;
        self.change_line(0);
    }

    fn change_line(&mut self, line: usize) {
        // The state at the start of `line` only depends on earlier lines.
        let line = line.min(self.line_states.len() - 1);
        self.line_states.truncate(line + 1);
        self.current_line = line;
    }

    fn highlight_line(&mut self, line: &str) -> Self::Iterator<'_> {
        let state = self
            .line_states
            .get(self.current_line)
            .cloned()
            .unwrap_or_default();
        let (tokens, end) = tokenize_line(self.dialect, line, state);
        self.current_line += 1;
        if self.line_states.len() > self.current_line {
            self.line_states[self.current_line] = end;
        } else {
            self.line_states.push(end);
        }
        tokens
            .into_iter()
            .filter(|t| !matches!(t.kind, TokenKind::Whitespace))
            .map(|t| (t.range, t.kind))
            .collect::<Vec<_>>()
            .into_iter()
    }

    fn current_line(&self) -> usize {
        self.current_line
    }
}

/// Maps a token to a color for the current theme (VS Code-like colors).
pub fn format(kind: &TokenKind, theme: &Theme) -> highlighter::Format<Font> {
    let dark = theme.extended_palette().is_dark;
    let color: Option<Color> = match (kind, dark) {
        (TokenKind::Keyword, true) => Some(color!(0x569cd6)),
        (TokenKind::Keyword, false) => Some(color!(0x0000c0)),
        (TokenKind::String, true) => Some(color!(0xce9178)),
        (TokenKind::String, false) => Some(color!(0xa31515)),
        (TokenKind::Number, true) => Some(color!(0xb5cea8)),
        (TokenKind::Number, false) => Some(color!(0x098658)),
        (TokenKind::Comment, true) => Some(color!(0x6a9955)),
        (TokenKind::Comment, false) => Some(color!(0x008000)),
        (TokenKind::QuotedIdent, true) => Some(color!(0x9cdcfe)),
        (TokenKind::QuotedIdent, false) => Some(color!(0x001080)),
        _ => None,
    };
    let font = matches!(kind, TokenKind::Comment).then_some(crate::ui::style::MONO_ITALIC);
    highlighter::Format { color, font }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn another_dialect_starts_over_at_the_first_line() {
        let mut h = SqlHighlighter::new(&Dialect::MySql);
        let _ = h.highlight_line("SELECT /* open");
        let _ = h.highlight_line("still a comment");
        assert_eq!(h.current_line(), 2);

        h.update(&Dialect::Postgres);
        assert_eq!((h.dialect, h.current_line()), (Dialect::Postgres, 0));
        let first = h.highlight_line("SELECT 1").next();
        assert_eq!(first, Some((0..6, TokenKind::Keyword)));
    }
}
