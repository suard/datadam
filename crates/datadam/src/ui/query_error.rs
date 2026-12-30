//! An error of a query: what went wrong, the SQL with the mistake marked, and
//! a tip.

use std::ops::Range;

use iced::widget::{button, column, container, row, space, text};
use iced::{Alignment, Element, Fill};

use datadam_core::domain::Dialect;
use datadam_core::domain::sql::{TokenKind, tokenize};

use crate::app::{Failure, Message};
use crate::ui::{highlight, style};

/// Lines around the mistake, and characters around it on a long line.
const LINES_BEFORE: usize = 2;
const LINES_AFTER: usize = 1;
const CHARS_AROUND: usize = 160;

/// `flash` (1 → 0) makes it glow at first.
pub fn view(failure: &Failure, dialect: Dialect, flash: f32) -> Element<'_, Message> {
    let e = &failure.explained;
    let code = failure.said.code.as_ref().map(|code| {
        text(format!("Error {code}"))
            .size(style::size::SMALL)
            .style(style::weak_text)
    });
    let copy = button(text("Copy").size(style::size::SMALL))
        .style(style::secondary)
        .padding([2, 8])
        .on_press(Message::Copy(failure.full_text(), "Error".into()));
    let title = row![
        text("✖").style(style::error_text),
        text(e.title)
            .size(style::size::HEADING)
            .font(style::BOLD)
            .style(style::error_text),
        space().width(Fill),
        code,
        copy,
    ]
    .spacing(8)
    .align_y(Alignment::Center);
    let snippet = e.place.as_ref().map(|place| {
        let lines = snippet(dialect, &failure.sql, place);
        container(column(lines.into_iter().map(line)).spacing(2))
            .padding([8, 10])
            .width(Fill)
            .style(style::code_box)
    });
    let tip = e.tip.as_ref().map(|tip| {
        row![
            text("Tip").font(style::BOLD).style(style::accent_text),
            text(tip).width(Fill)
        ]
        .spacing(8)
    });
    container(column![title, text(&e.text), snippet, tip].spacing(8))
        .padding(12)
        .width(Fill)
        .style(style::error_box(flash))
        .into()
}

/// A piece of a line in one colour.
#[derive(Debug, PartialEq)]
struct Piece {
    text: String,
    kind: TokenKind,
    marked: bool,
}

/// The lines to show of the SQL, cut into pieces.
fn snippet(dialect: Dialect, sql: &str, place: &Range<usize>) -> Vec<Vec<Piece>> {
    let line_of = |at: usize| sql[..at].matches('\n').count();
    let first = line_of(place.start).saturating_sub(LINES_BEFORE);
    let last = line_of(place.start) + LINES_AFTER;
    let tokens = tokenize(dialect, sql);
    let mut start = 0;
    let mut lines = Vec::new();
    for (i, line) in sql.split('\n').enumerate() {
        let whole = start..start + line.len();
        start = whole.end + 1;
        if (first..=last).contains(&i) {
            let shown = around(sql, &whole, place);
            let mut pieces = Vec::new();
            if shown.start > whole.start {
                pieces.push(dots());
            }
            for token in &tokens {
                cut(sql, token.kind, &token.range, &shown, place, &mut pieces);
            }
            if place.is_empty() && place.start == shown.end {
                pieces.push(missing());
            }
            if shown.end < whole.end {
                pieces.push(dots());
            }
            lines.push(pieces);
        }
    }
    // Empty lines at the edges say nothing.
    let blank = |line: &Vec<Piece>| line.iter().all(|p| !p.marked && p.text.trim().is_empty());
    while lines.first().is_some_and(blank) {
        lines.remove(0);
    }
    while lines.last().is_some_and(blank) {
        lines.pop();
    }
    lines
}

fn dots() -> Piece {
    Piece {
        text: "…".into(),
        kind: TokenKind::Comment,
        marked: false,
    }
}

/// Where the server expected more.
fn missing() -> Piece {
    Piece {
        text: " ".into(),
        kind: TokenKind::Whitespace,
        marked: true,
    }
}

/// The part of a line that is shown: all of it, or what is near the mistake.
fn around(sql: &str, line: &Range<usize>, place: &Range<usize>) -> Range<usize> {
    let middle = place.start.clamp(line.start, line.end);
    let before = sql[line.start..middle].char_indices().rev();
    let after = sql[middle..line.end].char_indices();
    let start = before.take(CHARS_AROUND).last();
    let end = after.map(|(i, _)| i).nth(CHARS_AROUND);
    start.map_or(line.start, |(i, _)| line.start + i)..end.map_or(line.end, |i| middle + i)
}

/// Adds the shown part of a token, in up to three pieces: before, in and after
/// the mistake.
fn cut(
    sql: &str,
    kind: TokenKind,
    token: &Range<usize>,
    shown: &Range<usize>,
    place: &Range<usize>,
    pieces: &mut Vec<Piece>,
) {
    let (from, to) = (token.start.max(shown.start), token.end.min(shown.end));
    if from >= to {
        return;
    }
    let (a, b) = (place.start.clamp(from, to), place.end.clamp(from, to));
    for (part, marked) in [(from..a, false), (a..b, true), (b..to, false)] {
        let text = sql[part.clone()].replace('\t', "    ").replace('\r', "");
        match pieces.last_mut() {
            _ if text.is_empty() => {}
            // One mark around the whole mistake.
            Some(last) if marked && last.marked => last.text += &text,
            _ => pieces.push(Piece { text, kind, marked }),
        }
        if !marked && part.end == a && place.is_empty() && place.start == a && a > from && a < to {
            pieces.push(missing());
        }
    }
}

/// A long line goes on below, between two pieces.
fn line<'a>(pieces: Vec<Piece>) -> Element<'a, Message> {
    row(pieces.into_iter().map(|piece| {
        let kind = piece.kind;
        let font = match kind {
            TokenKind::Comment => style::MONO_ITALIC,
            _ => style::MONO,
        };
        let label = text(piece.text).font(font);
        if piece.marked {
            container(label).style(style::mistake).into()
        } else {
            label
                .style(move |theme| text::Style {
                    color: highlight::format(&kind, theme).color,
                })
                .into()
        }
    }))
    .wrap()
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The lines with the mistake in brackets.
    fn shown(sql: &str, place: Range<usize>) -> Vec<String> {
        let line = |pieces: Vec<Piece>| {
            let text = |p: Piece| match p.marked {
                true => format!("[{}]", p.text),
                false => p.text,
            };
            pieces.into_iter().map(text).collect()
        };
        let lines = snippet(Dialect::MySql, sql, &place);
        lines.into_iter().map(line).collect()
    }

    #[test]
    fn the_mistake_is_marked_between_the_lines_around_it() {
        let sql = "SELECT *\nFROM item\n\nWHERE id == 1\nORDER BY id\nLIMIT 3";
        assert_eq!(
            shown(sql, 29..31),
            ["FROM item", "", "WHERE id [==] 1", "ORDER BY id"]
        );
        assert_eq!(shown("SELECT", 0..6), ["[SELECT]"]);
        // A part of a token.
        assert_eq!(shown("a = 'b", 4..5), ["a = [']b"]);
    }

    #[test]
    fn what_is_missing_is_a_gap() {
        assert_eq!(shown("SELECT * FROM", 13..13), ["SELECT * FROM[ ]"]);
        assert_eq!(shown("SELECT *\n", 8..8), ["SELECT *[ ]"]);
        assert_eq!(shown("", 0..0), ["[ ]"]);
    }

    #[test]
    fn a_long_line_is_cut_around_the_mistake() {
        let long = "é, ".repeat(200);
        let sql = format!("{long}x{long}");
        let lines = shown(&sql, long.len()..long.len() + 1);
        assert_eq!(lines.len(), 1);
        assert!(lines[0].starts_with('…') && lines[0].ends_with('…'));
        assert!(lines[0].contains("[x]"));
        assert_eq!(lines[0].chars().count(), 2 * CHARS_AROUND + 4);
    }
}
