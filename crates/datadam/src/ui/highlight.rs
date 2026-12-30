//! SQL syntax highlighting for iced's `text_editor`.

use std::ops::Range;

use iced::advanced::text::highlighter::{self, Highlighter};
use iced::{Color, Font, Theme, color};

use datadam_core::domain::Dialect;
use datadam_core::domain::sql::{LexState, TokenKind, tokenize_line};

/// The longest SQL, in bytes, that gets colours: iced colours all of it up to the
/// line in view in one go.
pub const COLOURED: usize = 64 * 1024;

/// Which colours the text of an editor has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Colours {
    On,
    /// The text became too long: what was coloured loses that again.
    Fading,
    /// Too long since the editor was empty, so there is nothing to take away.
    Off,
}

impl Colours {
    /// Of a text that goes into an empty editor.
    pub fn of_new(text: &str) -> Self {
        if text.len() <= COLOURED {
            Self::On
        } else {
            Self::Off
        }
    }

    /// Of a text that had these colours, and was edited to this one.
    pub fn of_edited(self, text: &str) -> Self {
        match (Self::of_new(text), self) {
            (Self::Off, Self::On) => Self::Fading,
            (Self::Off, before) => before,
            (now, _) => now,
        }
    }
}

/// Without colours it is still this highlighter: with another one iced makes a
/// new state for the editor, which has no focus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settings {
    pub dialect: Dialect,
    pub colours: Colours,
}

/// Line-by-line highlighter on top of [`datadam_core::domain::sql`]'s tokenizer. It remembers
/// the lexer state at the start of every line, so block comments and strings
/// that span lines are colored correctly.
pub struct SqlHighlighter {
    settings: Settings,
    /// `line_states[i]` is the lexer state at the start of line `i`.
    line_states: Vec<LexState>,
    current_line: usize,
}

impl Highlighter for SqlHighlighter {
    type Settings = Settings;
    type Highlight = TokenKind;
    type Iterator<'a> = std::vec::IntoIter<(Range<usize>, TokenKind)>;

    fn new(settings: &Self::Settings) -> Self {
        Self {
            settings: *settings,
            line_states: vec![LexState::Normal],
            current_line: 0,
        }
    }

    fn update(&mut self, settings: &Self::Settings) {
        self.settings = *settings;
        self.line_states.truncate(1);
        self.current_line = 0;
    }

    fn change_line(&mut self, line: usize) {
        if self.settings.colours != Colours::On {
            self.current_line = self.current_line.min(line);
            return;
        }
        // The state at the start of `line` only depends on earlier lines.
        let line = line.min(self.line_states.len() - 1);
        self.line_states.truncate(line + 1);
        self.current_line = line;
    }

    fn highlight_line(&mut self, line: &str) -> Self::Iterator<'_> {
        if self.settings.colours != Colours::On {
            self.current_line += 1;
            return Vec::new().into_iter();
        }
        let state = self
            .line_states
            .get(self.current_line)
            .cloned()
            .unwrap_or_default();
        let (tokens, end) = tokenize_line(self.settings.dialect, line, state);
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
        if self.settings.colours == Colours::Off {
            // Behind every line that comes in view: iced asks about none.
            return usize::MAX;
        }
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
        let settings = |dialect| Settings {
            dialect,
            colours: Colours::On,
        };
        let mut h = SqlHighlighter::new(&settings(Dialect::MySql));
        let _ = h.highlight_line("SELECT /* open");
        let _ = h.highlight_line("still a comment");
        assert_eq!(h.current_line(), 2);

        h.update(&settings(Dialect::Postgres));
        assert_eq!(
            (h.settings.dialect, h.current_line()),
            (Dialect::Postgres, 0)
        );
        let first = h.highlight_line("SELECT 1").next();
        assert_eq!(first, Some((0..6, TokenKind::Keyword)));
    }
    #[test]
    fn a_text_that_became_too_long_loses_its_colours_line_by_line() {
        let long = "x".repeat(COLOURED + 1);
        let settings = |colours| Settings {
            dialect: Dialect::MySql,
            colours,
        };
        assert_eq!(Colours::of_new(&long[1..]), Colours::On);
        assert_eq!(Colours::of_new(&long), Colours::Off);
        assert_eq!(Colours::Off.of_edited(&long), Colours::Off);
        assert_eq!(Colours::Off.of_edited("x"), Colours::On);
        let fading = Colours::On.of_edited(&long);
        assert_eq!(fading, Colours::Fading);
        assert_eq!(fading.of_edited(&long), Colours::Fading);

        let mut h = SqlHighlighter::new(&settings(Colours::On));
        let _ = h.highlight_line("SELECT 1");
        h.update(&settings(fading));
        for line in 0..3 {
            assert_eq!(h.current_line(), line);
            assert_eq!(h.highlight_line("SELECT 1").count(), 0);
        }
        h.change_line(1);
        assert_eq!(h.current_line(), 1);
        h.update(&settings(Colours::Off));
        assert_eq!(h.current_line(), usize::MAX, "no line is looked at");
        h.update(&settings(Colours::On));
        assert_eq!(h.current_line(), 0);
        assert!(h.highlight_line("SELECT 1").count() > 0);
    }
}
