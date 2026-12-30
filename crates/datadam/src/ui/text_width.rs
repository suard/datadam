//! How wide a text is, to cut it where the room ends.

use std::cell::RefCell;
use std::collections::HashMap;

use iced::advanced::graphics::text::Paragraph;
use iced::advanced::text::{self, Paragraph as _};
use iced::widget::text::Wrapping;
use iced::{Font, Size};

/// Characters are measured this large, so that rounding does not matter.
const MEASURED: f32 = 100.0;

thread_local! {
    /// The width of a character as a part of the size of the text. A drawing
    /// asks for every value on every frame, so each is measured only once.
    static WIDTHS: RefCell<HashMap<(char, Font), f32>> = RefCell::default();
}

#[cfg(test)]
thread_local! {
    /// How many characters were asked for so far.
    pub(crate) static LOOKED_UP: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// With an "…" in it a text is shaped in another way, that moves some letters
/// apart. It can be this much wider than its characters by themselves.
const SHAPED: f32 = 1.02;

/// How wide `s` is on one line.
pub fn text_width(s: &str, size: f32, font: Font) -> f32 {
    s.chars().map(|c| char_width(c, font)).sum::<f32>() * size
}

/// The same for a text that may be far wider than `room`: it stops measuring
/// there, with a width that is just over it.
pub fn width_within(s: &str, room: f32, size: f32, font: Font) -> f32 {
    let mut width = 0.0;
    for c in s.chars() {
        width += char_width(c, font) * size;
        if width > room {
            break;
        }
    }
    width
}

fn char_width(c: char, font: Font) -> f32 {
    #[cfg(test)]
    LOOKED_UP.set(LOOKED_UP.get() + 1);
    WIDTHS.with_borrow_mut(|widths| {
        *widths.entry((c, font)).or_insert_with(|| {
            let width = |s: &str| measure(s, MEASURED, font, f32::INFINITY).width;
            // White space at an end does not count, so it goes between others.
            let width = if c.is_whitespace() {
                width(&format!("|{c}|")) - width("||")
            } else {
                width(c.encode_utf8(&mut [0; 4]))
            };
            width / MEASURED
        })
    })
}

/// The size of a text that wraps within `room`.
pub fn measure(s: &str, size: f32, font: Font, room: f32) -> Size {
    Paragraph::with_text(text::Text {
        content: s,
        bounds: Size::new(room, f32::INFINITY),
        size: size.into(),
        line_height: text::LineHeight::default(),
        font,
        align_x: text::Alignment::Default,
        align_y: iced::alignment::Vertical::Top,
        shaping: text::Shaping::Auto,
        wrapping: Wrapping::WordOrGlyph,
    })
    .min_bounds()
}

/// All of `s` when it fits in `room` on one line, or as much as fits with an
/// "…" behind it. Says whether it was cut.
pub fn shorten(s: &str, room: f32, size: f32, font: Font) -> (String, bool) {
    shorten_lines(s, 1, room, size, font)
}

/// The same for a text that wraps between words, and within one that is wider
/// than a line.
pub fn shorten_lines(s: &str, lines: usize, room: f32, size: f32, font: Font) -> (String, bool) {
    // A sum of parts can come out a hair wider than the room it was made for.
    let room = room / size + 0.0001;
    let cut_room = room / SHAPED;
    let room = if lines > 1 { cut_room } else { room };
    let dots = char_width('…', font);
    let mut line = 1;
    let mut width = 0.0;
    // From the start of the word that a wrap takes along.
    let mut word = 0.0;
    let mut with_dots = 0;
    for (at, c) in s.char_indices() {
        let wide = char_width(c, font);
        if c == ' ' && line < lines {
            // A space at the end of a line may stick out.
            width += wide;
            word = 0.0;
        } else {
            if width + wide > room {
                if line == lines {
                    return (format!("{}…", &s[..with_dots]), true);
                }
                line += 1;
                width = if word + wide > room { 0.0 } else { word };
                word = width;
            }
            width += wide;
            word += wide;
            if c == ' ' {
                word = 0.0;
            }
        }
        if line < lines || width + dots <= cut_room {
            with_dots = at + c.len_utf8();
        }
    }
    (s.to_string(), false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::style;

    /// Loads the fonts of the app.
    fn fonts() {
        let size = Size::new(1.0, 1.0);
        drop(iced_test::Simulator::<()>::with_size(
            style::settings(),
            size,
            "",
        ));
    }

    const TEXTS: [&str; 10] = [
        "Open table",
        "2026-12-02 09:39:00",
        "grace.hopper@navy.example",
        "50+ rows",
        "billing_address_id",
        "UNITED STATES OF AMERICA",
        "WWWWWWWWWW",
        "Café Zürich, 1e étage",
        "AVATAR To Ty",
        "日本語のテキスト",
    ];

    #[test]
    fn width_is_that_of_the_font() {
        fonts();
        for font in [style::SANS, style::BOLD, style::MONO] {
            for s in TEXTS {
                let real = measure(s, 12.0, font, f32::INFINITY).width;
                let width = text_width(s, 12.0, font);
                // Letters that move closer together are not counted.
                assert!(width >= real - 0.5, "{s}: {width} for {real}");
                assert!(width <= real * 1.04 + 0.5, "{s}: {width} for {real}");
            }
        }
    }

    #[test]
    fn a_text_is_cut_only_where_the_room_ends() {
        fonts();
        let width = |s: &str| text_width(s, 12.0, style::SANS);
        for s in TEXTS {
            let all = (s.to_string(), false);
            assert_eq!(shorten(s, width(s), 12.0, style::SANS), all);
            let room = width(s) - 2.0;
            let (shown, cut) = shorten(s, room, 12.0, style::SANS);
            assert!(cut && shown.ends_with('…'), "{shown}");
            let real = measure(&shown, 12.0, style::SANS, f32::INFINITY).width;
            assert!(real <= room + 0.2, "{shown}: {real} in {room}");
            // One character more would hardly fit.
            let next = s.chars().nth(shown.chars().count() - 1).unwrap();
            let more = width(&shown) + width(&next.to_string());
            assert!(more * SHAPED >= room, "{shown}: {more} in {room}");
        }
        assert_eq!(shorten("", 100.0, 12.0, style::SANS).0, "");
    }

    #[test]
    fn a_wrapped_text_fills_its_lines_and_no_more() {
        fonts();
        let words = "permission denied for table refund. Ask the owner of the schema ".repeat(5);
        let glued = "customer_identification_number".repeat(9);
        let mixed = format!("No rows in: refund, {glued}");
        for text in [words.trim(), &glued, &mixed] {
            for lines in 1..=4 {
                let (shown, cut) = shorten_lines(text, lines, 220.0, 12.0, style::SANS);
                assert!(cut);
                let line = measure("x", 12.0, style::SANS, 220.0).height;
                let real = measure(&shown, 12.0, style::SANS, 220.0).height;
                assert_eq!((real / line).round() as usize, lines, "{lines} of {shown}");
            }
        }
        let short = "No rows in: refund";
        let all = (short.to_string(), false);
        assert_eq!(shorten_lines(short, 3, 220.0, 12.0, style::SANS), all);
    }
}
