//! The release notes: one `## <version>` section of `CHANGELOG.md`.

use anyhow::{Result, bail};
use datadam_core::domain::update::Version;

const MAX_CHARS: usize = 8000;

/// The text under `## <version>`, up to the next `## ` heading.
pub fn section(changelog: &str, version: Version) -> Result<String> {
    let heading = format!("## {version}");
    let mut lines = changelog.lines();
    if !lines.any(|line| line.trim_end() == heading) {
        bail!("CHANGELOG.md has no section {heading:?}");
    }
    let body: Vec<&str> = lines.take_while(|line| !line.starts_with("## ")).collect();
    let notes = body.join("\n").trim().to_string();
    if notes.is_empty() {
        bail!("The section {heading:?} in CHANGELOG.md is empty");
    }
    let chars = notes.chars().count();
    if chars > MAX_CHARS {
        bail!(
            "The section {heading:?} in CHANGELOG.md has {chars} characters; \
             at most {MAX_CHARS} are allowed"
        );
    }
    Ok(notes)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CHANGELOG: &str = "# Changelog\n\nIntro\n\n## 0.2.0\n\n### New\n\n- Faster\n- Één\n\n\
                             ## 0.1.10\n\n- Ten\n\n## 0.1.1\n\n## 0.1.0\n\n- First\n";

    fn notes(changelog: &str, version: &str) -> Result<String, String> {
        section(changelog, version.parse().unwrap()).map_err(|e| e.to_string())
    }

    #[test]
    fn the_notes_are_the_section_of_exactly_that_version() {
        assert_eq!(
            notes(CHANGELOG, "0.2.0").unwrap(),
            "### New\n\n- Faster\n- Één"
        );
        assert_eq!(notes(CHANGELOG, "0.1.10").unwrap(), "- Ten");
        assert_eq!(notes(CHANGELOG, "0.1.0").unwrap(), "- First");
        let windows = CHANGELOG.replace('\n', "\r\n");
        assert_eq!(
            notes(&windows, "0.2.0").unwrap(),
            "### New\n\n- Faster\n- Één"
        );
    }

    #[test]
    fn a_missing_or_empty_section_fails() {
        assert_eq!(
            notes(CHANGELOG, "0.3.0").unwrap_err(),
            "CHANGELOG.md has no section \"## 0.3.0\""
        );
        assert_eq!(
            notes(CHANGELOG, "0.1.1").unwrap_err(),
            "The section \"## 0.1.1\" in CHANGELOG.md is empty"
        );
    }

    #[test]
    fn at_most_8000_characters() {
        let changelog = |n: usize| format!("## 1.0.0\n{}\n", "é".repeat(n));
        assert!(notes(&changelog(8000), "1.0.0").is_ok());
        assert_eq!(
            notes(&changelog(8001), "1.0.0").unwrap_err(),
            "The section \"## 1.0.0\" in CHANGELOG.md has 8001 characters; at most 8000 are allowed"
        );
    }
}
