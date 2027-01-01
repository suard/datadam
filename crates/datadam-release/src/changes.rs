//! The changes that are not in a version yet: one file each in `changes/`, so
//! that two changes never conflict in `CHANGELOG.md`. See "Changes" in
//! CONTRIBUTING.md for the form.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, bail, ensure};

pub const FOLDER: &str = "changes";

/// Says what the folder is for, and keeps it in git when it is empty.
const ABOUT: &str = "README.md";

/// What a point can be under, in the order of the notes. Points without a
/// heading come first.
const HEADINGS: [&str; 2] = ["Some things work in another way now:", "Also better:"];

/// The changes in the order of the notes.
#[derive(Debug)]
pub struct Changes {
    pub files: Vec<PathBuf>,
    /// The text for under the heading of the version. Empty without files.
    pub notes: String,
}

/// Reads all files in `dir`. One that is not in the right form is an error.
pub fn read(dir: &Path) -> Result<Changes> {
    let files = files(dir)?;
    let mut groups = vec![Vec::new(); HEADINGS.len() + 1];
    for file in &files {
        let text = std::fs::read_to_string(file)
            .with_context(|| format!("Reading {} failed", shown(file)))?;
        add(&text, &mut groups).with_context(|| shown(file))?;
    }

    let parts = groups
        .iter()
        .enumerate()
        .filter(|(_, points)| !points.is_empty());
    let parts: Vec<String> = parts
        .map(|(group, points)| match group {
            0 => points.join("\n"),
            _ => format!("{}\n\n{}", HEADINGS[group - 1], points.join("\n")),
        })
        .collect();
    Ok(Changes {
        files,
        notes: parts.join("\n\n"),
    })
}

/// The files with changes: by number, and those without one after that, by name.
pub fn files(dir: &Path) -> Result<Vec<PathBuf>> {
    let entries = match std::fs::read_dir(dir) {
        // Git does not keep an empty folder.
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        entries => entries.with_context(|| format!("Reading {} failed", dir.display()))?,
    };
    let mut files = Vec::new();
    for entry in entries {
        let path = entry?.path();
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        // The second is what the Finder leaves behind.
        if name == ABOUT || name == ".DS_Store" {
            continue;
        }
        let stem = name.strip_suffix(".md").unwrap_or_default().to_string();
        let plain = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-';
        ensure!(
            path.is_file() && !stem.is_empty() && stem.chars().all(plain),
            "{} is not a file with a name like 33.md, 33-export.md or sort-icon.md",
            shown(&path)
        );
        let digits = stem.split('-').next().unwrap_or_default();
        let number = digits.parse::<u64>().unwrap_or(u64::MAX);
        files.push((number, stem, path));
    }
    files.sort();
    Ok(files.into_iter().map(|(_, _, path)| path).collect())
}

/// Puts each point of `text` in the group of its heading.
fn add(text: &str, groups: &mut [Vec<String>]) -> Result<()> {
    let mut group = 0;
    let mut empty = true;
    for (n, line) in text.lines().enumerate() {
        if line.is_empty() {
            continue;
        }
        if let Some(heading) = HEADINGS.iter().position(|heading| *heading == line) {
            with_a_point(group, group > 0 && empty)?;
            (group, empty) = (heading + 1, true);
        } else if is_point(line) {
            groups[group].push(line.to_string());
            empty = false;
        } else {
            bail!(
                "line {} has to be one point, as \"- It is faster.\" or \"- It is faster. (by Name)\", \
                 on one line however long it is, or one of the headings {HEADINGS:?}",
                n + 1
            );
        }
    }
    with_a_point(group, empty)
}

fn with_a_point(group: usize, empty: bool) -> Result<()> {
    match group {
        _ if !empty => Ok(()),
        0 => bail!("The file has no point"),
        _ => bail!("{:?} has no point", HEADINGS[group - 1]),
    }
}

fn is_point(line: &str) -> bool {
    line.strip_prefix("- ").is_some_and(|point| {
        !point.starts_with(char::is_whitespace)
            && point.ends_with(['.', ')'])
            && !point.contains(char::is_control)
    })
}

/// The path of a change as a person knows it.
pub fn shown(path: &Path) -> String {
    let name = path.file_name().unwrap_or_default();
    format!("{FOLDER}/{}", name.to_string_lossy())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TempDir;

    fn folder(files: &[(&str, &str)]) -> TempDir {
        let dir = TempDir::new();
        for (name, text) in files {
            std::fs::write(dir.path().join(name), text).unwrap();
        }
        dir
    }

    fn notes(files: &[(&str, &str)]) -> String {
        read(folder(files).path()).unwrap().notes
    }

    fn problem(name: &str, text: &str) -> String {
        format!("{:#}", read(folder(&[(name, text)]).path()).unwrap_err())
    }

    /// What CI says about a change that is not in the right form.
    #[test]
    fn the_changes_in_this_repo_are_in_the_right_form() {
        if let Err(e) = read(&crate::root().join(FOLDER)) {
            panic!("{e:#}. See \"Changes\" in CONTRIBUTING.md");
        }
    }

    #[test]
    fn nothing_to_tell_is_fine() {
        let none = folder(&[("README.md", "What this folder is\n")]);
        assert_eq!(read(none.path()).unwrap().notes, "");
        assert!(read(none.path()).unwrap().files.is_empty());
        let missing = none.path().join("none");
        assert!(read(&missing).unwrap().files.is_empty());
    }

    #[test]
    fn the_order_is_by_number_and_then_by_name() {
        let files = [
            ("sort-icon.md", "- No number.\n"),
            ("100.md", "- Hundred.\n"),
            ("9-export.md", "- Nine, export. (by Tim Fennis)\n"),
            ("9.md", "- Nine.\n- Nine again.\n"),
            ("about.md", "- Also no number.\n"),
        ];
        let expected = "- Nine.\n- Nine again.\n- Nine, export. (by Tim Fennis)\n- Hundred.\n\
                        - Also no number.\n- No number.";
        assert_eq!(notes(&files), expected);
        let mut other = files;
        other.reverse();
        assert_eq!(notes(&other), expected);
    }

    #[test]
    fn points_under_the_same_heading_come_together() {
        let files = [
            ("1.md", "Also better:\n\n- B1.\n"),
            (
                "2.md",
                "- A2.\n\nAlso better:\n\n- B2.\n\nSome things work in another way now:\n\n- C2.\n",
            ),
            ("3.md", "- A3.\r\n\r\nAlso better:\r\n- B3.\r\n"),
        ];
        assert_eq!(
            notes(&files),
            "- A2.\n- A3.\n\nSome things work in another way now:\n\n- C2.\n\n\
             Also better:\n\n- B1.\n- B2.\n- B3."
        );
        assert_eq!(notes(&files[..1]), "Also better:\n\n- B1.");
    }

    #[test]
    fn another_form_is_refused_and_says_where() {
        for (text, why) in [
            ("", "has no point"),
            ("\n\n", "has no point"),
            ("Faster.\n", "line 1"),
            ("- Good.\n* Bad.\n", "line 2"),
            ("- Good.\n  and more.\n", "line 2"),
            ("-  Two spaces.\n", "line 1"),
            ("- \n", "line 1"),
            ("- No end\n", "line 1"),
            ("- A space after. \n", "line 1"),
            ("- A\ttab.\n", "line 1"),
            ("## 0.12.0\n\n- Good.\n", "line 1"),
            ("Also faster:\n\n- Good.\n", "line 1"),
            ("- Good.\n\nAlso better:\n", "\"Also better:\" has no point"),
            (
                "Also better:\n\nSome things work in another way now:\n\n- Good.\n",
                "\"Also better:\" has no point",
            ),
        ] {
            let problem = problem("33.md", text);
            assert!(problem.contains("changes/33.md"), "{text:?}: {problem}");
            assert!(problem.contains(why), "{text:?}: {problem}");
        }
    }

    #[test]
    fn a_file_that_would_be_left_out_is_refused() {
        for name in [
            "33.txt",
            "33",
            "Export.md",
            ".33.md",
            "a b.md",
            ".md",
            "readme.MD",
        ] {
            let problem = problem(name, "- Good.\n");
            assert!(problem.contains(&format!("changes/{name}")), "{problem}");
        }
        let dir = folder(&[]);
        std::fs::create_dir(dir.path().join("33.md")).unwrap();
        assert!(read(dir.path()).is_err());
        std::fs::write(dir.path().join(".DS_Store"), "x").unwrap();
        std::fs::remove_dir(dir.path().join("33.md")).unwrap();
        assert!(read(dir.path()).unwrap().files.is_empty());
    }

    /// Only what is released already: whoever makes a version may write in its
    /// section what they like.
    #[test]
    fn every_point_until_0_11_1_has_the_right_form() {
        let newer = "\n## 999.0.0\n\n- By hand!\n\n## ";
        let changelog = crate::changelog().unwrap().replacen("\n## ", newer, 1);
        let (_, released) = changelog.split_once("\n## 0.11.1\n").unwrap();
        let points: Vec<_> = released.lines().filter(|l| l.starts_with("- ")).collect();
        assert!(points.len() > 100);
        let text = points.join("\n");
        assert_eq!(notes(&[("1.md", &text)]), text);
    }
}
