//! Numbers, sizes and long texts for people.

use std::borrow::Cow;

/// `1,234,567`.
pub fn thousands(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, d) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(d);
    }
    out
}

/// The start of a text of so many characters, that says how long it is.
pub fn start_of(start: &str, chars: usize) -> String {
    format!("{start}… ({} characters)", thousands(chars as u64))
}

/// Of a text with more bytes the characters are not counted: that reads all of it.
const COUNTED: usize = 200_000;

/// A text of at most `max` characters, or as many of its first ones and how long it
/// is.
pub fn cut(s: &str, max: usize) -> Cow<'_, str> {
    match s.char_indices().nth(max) {
        Some((end, _)) if s.len() > COUNTED => {
            format!("{}… ({})", &s[..end], human_size(s.len() as u64)).into()
        }
        Some((end, _)) => start_of(&s[..end], s.chars().count()).into(),
        None => s.into(),
    }
}

/// The lines of a text as iced draws them. Two different characters for the end of a
/// line are one end: "\r\n", and also "\n\r".
pub fn lines(text: &str) -> impl Iterator<Item = &str> {
    let mut rest = Some(text);
    std::iter::from_fn(move || {
        let text = rest?;
        let Some(end) = text.find(['\n', '\r']) else {
            return rest.take();
        };
        let both = text[end..].starts_with("\r\n") || text[end..].starts_with("\n\r");
        rest = Some(&text[end + 1 + usize::from(both)..]);
        Some(&text[..end])
    })
}

/// `0 B`, `1023 B`, `1.5 KiB`, `12.4 MiB`: binary units, one decimal above
/// bytes.
pub fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["KiB", "MiB", "GiB", "TiB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut size = bytes as f64 / 1024.0;
    let mut unit = 0;
    while size >= 1024.0 && unit < UNITS.len() - 1 {
        size /= 1024.0;
        unit += 1;
    }
    format!("{size:.1} {}", UNITS[unit])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thousands_separators() {
        assert_eq!(thousands(0), "0");
        assert_eq!(thousands(999), "999");
        assert_eq!(thousands(1204), "1,204");
        assert_eq!(thousands(1_234_567), "1,234,567");
        assert_eq!(thousands(u64::MAX), "18,446,744,073,709,551,615");
    }

    #[test]
    fn a_long_text_says_how_long_it_is() {
        assert_eq!(cut("één", 3), "één");
        assert_eq!(cut("drie", 3), "dri… (4 characters)");
        assert_eq!(cut(&"é".repeat(1204), 1), "é… (1,204 characters)");
    }

    #[test]
    fn of_a_very_long_text_the_size_is_said() {
        assert_eq!(cut(&"a".repeat(100_000), 1), "a… (100,000 characters)");
        assert_eq!(cut(&"é".repeat(1024 * 1024), 1), "é… (2.0 MiB)");
    }

    #[test]
    fn sizes_in_binary_units() {
        assert_eq!(human_size(0), "0 B");
        assert_eq!(human_size(1023), "1023 B");
        assert_eq!(human_size(1536), "1.5 KiB");
        assert_eq!(human_size(13_002_342), "12.4 MiB");
        assert_eq!(human_size(5 * 1024u64.pow(3)), "5.0 GiB");
        assert_eq!(human_size(3 * 1024u64.pow(4)), "3.0 TiB");
    }
}
