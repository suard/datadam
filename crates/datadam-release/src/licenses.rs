//! Makes `Licenses.txt`, the file in the app with the licenses of everything
//! that is in it: the crates, the fonts and Rust's standard library.

mod crates;
mod rust;

use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::Path;

use anyhow::{Context as _, Result, ensure};

/// What the file says first.
const INTRO: &str = "\
THE LICENSES OF THE SOFTWARE IN DATADAM

Datadam is made with software and fonts of others. This file lists them, and
then has the texts of their licenses. A text that is for more than one of them
is here once, with the names of all.";

/// A license text, or a file that belongs to one, such as a NOTICE.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Text(String);

impl Text {
    /// Without the differences that nobody sees, so that equal texts are equal.
    fn new(text: &str) -> Self {
        let text = text.trim_start_matches('\u{feff}').replace("\r\n", "\n");
        let lines: Vec<&str> = text.lines().map(str::trim_end).collect();
        Self(lines.join("\n").trim_matches('\n').to_owned())
    }

    fn read(path: &Path) -> Result<Self> {
        let bytes =
            std::fs::read(path).with_context(|| format!("Reading {} failed", path.display()))?;
        Ok(Self::new(&String::from_utf8_lossy(&bytes)))
    }
}

/// Something of others in the app.
#[derive(Debug, Clone)]
struct Part {
    /// With the version, if it has one.
    name: String,
    /// The name of its license, as its makers write it.
    license: String,
    /// Where it comes from, and what else there is to know.
    about: Vec<String>,
    texts: Vec<Text>,
}

/// The text of the file, for the app that is built from the checkout at `root`.
/// The same checkout and the same Rust give the same text.
pub fn file(root: &Path) -> Result<String> {
    let mut parts = crates::parts(root)?;
    parts.extend(fonts(&root.join("assets/fonts"))?);
    parts.extend(rust::parts(root)?);
    render(parts)
}

/// The fonts in `dir`. The license of `Inter-Bold.ttf` is `Inter-LICENSE.txt`.
fn fonts(dir: &Path) -> Result<Vec<Part>> {
    let mut families: Vec<String> = crates::names(dir)?
        .iter()
        .filter(|file| file.ends_with(".ttf") || file.ends_with(".otf"))
        .map(|file| file.split(['-', '.']).next().unwrap_or(file).to_owned())
        .collect();
    families.sort();
    families.dedup();
    let part = |family: String| {
        Ok(Part {
            texts: vec![Text::read(&dir.join(format!("{family}-LICENSE.txt")))?],
            name: format!("{family} (font)"),
            license: "OFL-1.1".into(),
            about: Vec::new(),
        })
    };
    families.into_iter().map(part).collect()
}

fn render(mut parts: Vec<Part>) -> Result<String> {
    parts.sort_by_cached_key(|part| (part.name.to_lowercase(), part.name.clone()));
    let mut out = format!("{INTRO}\n\n\nWHAT IS IN DATADAM\n");
    let mut texts: Vec<(&str, Vec<&str>)> = Vec::new();
    let mut places: HashMap<&str, usize> = HashMap::new();
    for part in &parts {
        ensure!(!part.texts.is_empty(), "{} has no license text", part.name);
        let _ = write!(out, "\n{}\n    License: {}\n", part.name, part.license);
        for line in &part.about {
            let _ = writeln!(out, "{}", wrapped(line.split(' '), "    "));
        }
        for Text(text) in &part.texts {
            let place = *places.entry(text).or_insert_with(|| {
                texts.push((text, Vec::new()));
                texts.len() - 1
            });
            let names = &mut texts[place].1;
            if names.last() != Some(&part.name.as_str()) {
                names.push(&part.name);
            }
        }
    }
    let line = "=".repeat(WIDTH);
    let _ = write!(out, "\n\nTHE TEXTS\n");
    for (text, names) in texts {
        let last = names.len() - 1;
        let names = names.iter().enumerate().map(|(i, name)| {
            let comma = if i == last { "" } else { "," };
            format!("{name}{comma}")
        });
        let names: Vec<String> = names.collect();
        let names = wrapped(names.iter().map(String::as_str), "");
        let _ = write!(out, "\n{line}\nFor:\n{names}\n{line}\n\n{text}\n");
    }
    Ok(out)
}

/// How many characters there are on a line, where this file decides that.
const WIDTH: usize = 80;

/// `words` on lines that start with `indent`. A word is never broken.
fn wrapped<'a>(words: impl Iterator<Item = &'a str>, indent: &str) -> String {
    let mut lines = vec![indent.to_owned()];
    for word in words {
        let line = lines.last_mut().expect("there is always a line");
        let empty = line.len() == indent.len();
        if !empty && line.chars().count() + 1 + word.chars().count() > WIDTH {
            lines.push(format!("{indent}{word}"));
        } else {
            if !empty {
                line.push(' ');
            }
            line.push_str(word);
        }
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TempDir;

    fn part(name: &str, texts: &[&str]) -> Part {
        Part {
            name: name.into(),
            license: "MIT".into(),
            about: vec![format!("Source: https://example.test/{name}")],
            texts: texts.iter().map(|text| Text::new(text)).collect(),
        }
    }

    #[test]
    fn the_file_has_equal_texts_once_with_all_they_are_for() {
        let parts = vec![
            part("b 2.0.0", &["Copyright B\r\n\r\nFree  \r\n"]),
            part("a 1.0.0", &["\nCopyright A\n", "Copyright B\n\nFree"]),
        ];
        let line = "=".repeat(80);
        let expected = format!(
            "{INTRO}\n\n\nWHAT IS IN DATADAM\n\n\
             a 1.0.0\n    License: MIT\n    Source: https://example.test/a 1.0.0\n\n\
             b 2.0.0\n    License: MIT\n    Source: https://example.test/b 2.0.0\n\n\n\
             THE TEXTS\n\n\
             {line}\nFor:\na 1.0.0\n{line}\n\nCopyright A\n\n\
             {line}\nFor:\na 1.0.0, b 2.0.0\n{line}\n\nCopyright B\n\nFree\n"
        );
        assert_eq!(render(parts.clone()).unwrap(), expected);
        let turned = parts.into_iter().rev().collect();
        assert_eq!(render(turned).unwrap(), expected);
    }

    #[test]
    fn a_part_without_a_text_is_an_error() {
        let error = render(vec![part("a 1.0.0", &[])]).unwrap_err();
        assert_eq!(error.to_string(), "a 1.0.0 has no license text");
    }

    #[test]
    fn long_lines_are_broken_between_words() {
        let word = "x".repeat(50);
        assert_eq!(
            wrapped([&*word, &*word, "y"].into_iter(), "  "),
            format!("  {word}\n  {word} y")
        );
    }

    #[test]
    fn a_font_needs_its_license_beside_it() {
        let dir = TempDir::new();
        let write = |name: &str| std::fs::write(dir.path().join(name), "Copyright F").unwrap();
        write("Fine-Bold.ttf");
        write("Fine-Regular.ttf");
        write("Fine-LICENSE.txt");
        let found = fonts(dir.path()).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].name, "Fine (font)");
        write("Other-Regular.ttf");
        let error = fonts(dir.path()).unwrap_err().to_string();
        assert!(error.contains("Other-LICENSE.txt"), "{error}");
    }
}
