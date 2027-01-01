//! How wide a text is, to cut it where the room ends.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ops::Range;

use iced::advanced::graphics::text::Paragraph;
use iced::advanced::text::{self, Paragraph as _};
use iced::widget::text::Wrapping;
use iced::{Font, Size};

/// Characters are measured this large, so that rounding does not matter.
const MEASURED: f32 = 100.0;

/// How many characters have a place of their own: Latin ones, with accents.
const COMMON: usize = 0x180;

thread_local! {
    /// The width of a character as a part of the size of the text. A drawing
    /// asks for every value on every frame, so each is measured only once.
    static WIDTHS: RefCell<HashMap<(char, Font), f64>> = RefCell::default();
    /// The same for the characters of most texts, which is faster to look in.
    static COMMON_WIDTHS: RefCell<Vec<(Font, [f64; COMMON])>> = RefCell::default();
}

#[cfg(test)]
thread_local! {
    /// How many texts were laid out to measure them.
    pub(crate) static LAID_OUT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
thread_local! {
    /// How many characters were asked for so far.
    pub(crate) static LOOKED_UP: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// With an "…" in it a text is shaped in another way, that moves some letters
/// apart. It can be this much wider than its characters by themselves.
pub const SHAPED: f32 = 1.02;

/// How wide `s` is on one line.
pub fn text_width(s: &str, size: f32, font: Font) -> f32 {
    let widths = s.chars().map(|c| char_width(c, font));
    (widths.sum::<f64>() * f64::from(size)) as f32
}

/// The same for a text that may be far wider than `room`: it stops measuring
/// there, with a width that is just over it.
pub fn width_within(s: &str, room: f32, size: f32, font: Font) -> f32 {
    let mut sum = 0.0;
    let mut width = 0.0;
    for c in s.chars() {
        sum += char_width(c, font);
        width = (sum * f64::from(size)) as f32;
        if width > room {
            break;
        }
    }
    width
}

/// For a text of size 1. Not an `f32`: the rounding of a long text would add up,
/// and then two sums of the same text differ.
pub(crate) fn char_width(c: char, font: Font) -> f64 {
    #[cfg(test)]
    LOOKED_UP.set(LOOKED_UP.get() + 1);
    let place = c as usize;
    if place >= COMMON {
        return WIDTHS
            .with_borrow_mut(|widths| *widths.entry((c, font)).or_insert_with(|| one(c, font)));
    }
    COMMON_WIDTHS.with_borrow_mut(|fonts| {
        let known = fonts.iter().position(|(f, _)| *f == font);
        let known = known.unwrap_or_else(|| {
            fonts.push((font, [f64::NAN; COMMON]));
            fonts.len() - 1
        });
        let width = &mut fonts[known].1[place];
        if width.is_nan() {
            *width = one(c, font);
        }
        *width
    })
}

/// Measures a character.
fn one(c: char, font: Font) -> f64 {
    let width = |s: &str| measure(s, MEASURED, font, f32::INFINITY).width;
    // White space at an end does not count, so it goes between others.
    let width = if c.is_whitespace() {
        width(&format!("|{c}|")) - width("||")
    } else {
        width(c.encode_utf8(&mut [0; 4]))
    };
    f64::from(width / MEASURED)
}

/// The size of a text that wraps within `room`.
pub fn measure(s: &str, size: f32, font: Font, room: f32) -> Size {
    laid_out(s, size, font, room).min_bounds()
}

/// What is drawn as one sign: a letter with its accents, a flag, a joined emoji.
pub struct Sign {
    /// Its part of the text.
    pub bytes: Range<usize>,
    pub x: f32,
    pub width: f32,
    /// In a text from right to left: its start is at the right.
    pub backwards: bool,
}

/// The signs of one line of text, from left to right, where they are drawn.
pub fn signs(s: &str, size: f32, font: Font) -> Vec<Sign> {
    let text = laid_out(s, size, font, f32::INFINITY);
    let mut signs: Vec<Sign> = Vec::new();
    for glyph in text.buffer().layout_runs().flat_map(|run| run.glyphs) {
        let bytes = glyph.start..glyph.end;
        match signs.last_mut() {
            // An accent can be a glyph of its own.
            Some(sign) if sign.bytes == bytes => sign.width += glyph.w,
            _ => signs.push(Sign {
                bytes,
                x: glyph.x,
                width: glyph.w,
                backwards: glyph.level.is_rtl(),
            }),
        }
    }
    signs
}

fn laid_out(s: &str, size: f32, font: Font, room: f32) -> Paragraph {
    #[cfg(test)]
    LAID_OUT.set(LAID_OUT.get() + 1);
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
}

/// All of `s` when it fits in `room` on one line, or as much as fits with an
/// "…" behind it. Says whether it was cut.
pub fn shorten(s: &str, room: f32, size: f32, font: Font) -> (String, bool) {
    shorten_lines(s, 1, room, size, font)
}

/// The same for a text that wraps between words, and within one that is wider
/// than a line.
pub fn shorten_lines(s: &str, lines: usize, room: f32, size: f32, font: Font) -> (String, bool) {
    let room = room_of_size_1(room, size);
    let cut_room = room / f64::from(SHAPED);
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

/// As [`shorten_lines`], with the "…" in the middle: names often differ only
/// at their end. The port of a server at the end stays whole.
pub fn shorten_middle(s: &str, lines: usize, room: f32, size: f32, font: Font) -> (String, bool) {
    if !shorten_lines(s, lines, room, size, font).1 {
        return (s.to_string(), false);
    }
    let line = f64::from(room / size / SHAPED);
    let mut all = line * lines as f64;
    loop {
        let shown = both_ends(s, all, font);
        // A wrap can leave a part of a line empty, also at the "…".
        if all <= line || wrapped(&shown, room, size, font) <= lines {
            return (shown, true);
        }
        all = (all * 0.95).max(line);
    }
}

/// Room as a part of the size of the text. A width that was rounded, or is the
/// sum of parts, can be a hair less than the text it was made for.
fn room_of_size_1(room: f32, size: f32) -> f64 {
    f64::from(room) / f64::from(size) * (1.0 + 1e-6) + 0.0001
}

/// How many lines `s` takes when it wraps within `room`.
pub(super) fn wrapped(s: &str, room: f32, size: f32, font: Font) -> usize {
    let height = |s: &str| measure(s, size, font, room).height;
    (height(s) / height("x")).round() as usize
}

/// The start and the end of `s` with an "…" between them, within `room` for a
/// text of size 1.
fn both_ends(s: &str, room: f64, font: Font) -> String {
    let room = (room - char_width('…', font)).max(0.0);
    let port = room_of_size_1(text_width(port(s), 1.0, font), 1.0);
    let end_room = (room / 2.0).max(port).min(room);
    let mut end = s.len();
    let mut end_width = 0.0;
    for (at, c) in s.char_indices().rev() {
        let wide = char_width(c, font);
        if end_width + wide > end_room {
            break;
        }
        end = at;
        end_width += wide;
    }
    let mut start = 0;
    let mut start_width = 0.0;
    for (at, c) in s[..end].char_indices() {
        start_width += char_width(c, font);
        if start_width > room - end_width {
            break;
        }
        start = at + c.len_utf8();
    }
    format!("{}…{}", &s[..start], &s[end..])
}

/// The ":5432" at the end of a server, or nothing.
pub fn port(s: &str) -> &str {
    let digits = |at: &usize| {
        let after = &s[at + 1..];
        !after.is_empty() && after.bytes().all(|b| b.is_ascii_digit())
    };
    s.rfind(':').filter(digits).map_or("", |at| &s[at..])
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::ui::style;

    /// Loads the fonts of the app.
    pub(crate) fn fonts() {
        let size = Size::new(1.0, 1.0);
        drop(iced_test::Simulator::<()>::with_size(
            style::settings(),
            size,
            "",
        ));
        // Another test may have shaped words before the fonts were there.
        crate::ui::shaped_words::forget_old();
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
    fn a_long_text_fits_in_its_own_width() {
        fonts();
        for font in [style::SANS, style::BOLD, style::MONO] {
            for size in [12.0, 14.0] {
                for count in [100, 270, 1_000, 10_000, 100_000] {
                    let s: String = TEXTS.concat().chars().cycle().take(count).collect();
                    let width = text_width(&s, size, font);
                    assert!(!shorten(&s, width, size, font).1, "{count} at {size}");
                    assert_eq!(width_within(&s, width, size, font), width);
                    let less = width - 2.0;
                    assert!(shorten(&s, less, size, font).1, "{count} at {size}");
                    assert!(width_within(&s, less, size, font) > less);
                }
            }
        }
    }

    #[test]
    fn a_name_cut_in_the_middle_keeps_both_ends() {
        fonts();
        let middle = |s: &str, room| shorten_middle(s, 1, room, 12.0, style::SANS);
        for s in TEXTS {
            let all = text_width(s, 12.0, style::SANS);
            assert_eq!(middle(s, all), (s.to_string(), false));
            for room in [all - 2.0, all / 2.0 + 12.0] {
                let (shown, cut) = middle(s, room);
                let (start, end) = shown.split_once('…').unwrap();
                assert!(cut && s.starts_with(start) && s.ends_with(end), "{shown}");
                assert!(!start.is_empty() && !end.is_empty(), "{shown}");
                let real = measure(&shown, 12.0, style::SANS, f32::INFINITY).width;
                assert!(real <= room + 0.2, "{shown}: {real} in {room}");
            }
        }
        // With no room at all there is still something to see.
        assert_eq!(middle("a name", 0.0).0, "…");
    }

    #[test]
    fn a_port_stays_whole() {
        fonts();
        let server = "127.0.0.1:32845";
        let room = |s: &str| text_width(s, 12.0, style::MONO) * SHAPED;
        for (least, shown) in [("…:32845", "…:32845"), ("12…:32845", "12…:32845")] {
            let cut = shorten_middle(server, 1, room(least) + 0.1, 12.0, style::MONO);
            assert_eq!(cut, (shown.to_string(), true));
        }
        assert_eq!(port("shop on db:5432"), ":5432");
        for none in ["db", "db:", "a:b", "5432", ""] {
            assert_eq!(port(none), "");
        }
    }

    #[test]
    fn both_ends_fit_in_the_lines() {
        fonts();
        let words = "production of the shop in Amsterdam ".repeat(20);
        for text in [format!("{words}B"), format!("{}B", "x".repeat(400))] {
            for (lines, room) in [(1, 220.0), (2, 220.0), (2, 90.0), (3, 400.0)] {
                let (shown, cut) = shorten_middle(&text, lines, room, 12.0, style::SANS);
                assert!(
                    cut && shown.contains('…') && shown.ends_with('B'),
                    "{shown}"
                );
                let line = measure("x", 12.0, style::SANS, room).height;
                let real = measure(&shown, 12.0, style::SANS, room).height;
                let real = (real / line).round() as usize;
                // One long word goes on after the "…" on a new line.
                let full = real == lines || !text.contains(' ');
                assert!(real <= lines && full, "{real} for {lines}: {shown}");
            }
        }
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
