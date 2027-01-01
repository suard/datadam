//! Makes the checkout ready for the next version: what changed goes from
//! `changes/` to `CHANGELOG.md`, and the version in `Cargo.toml` and
//! `Cargo.lock`.

use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, ensure};
use datadam_core::domain::update::Version;

use crate::{changes, notes};

/// Changes the files in `root`. Everything is checked before the first one is
/// written; git keeps what was there.
pub fn prepare(root: &Path, version: Version) -> Result<()> {
    let read = |name: &str| {
        std::fs::read_to_string(root.join(name)).with_context(|| format!("Reading {name} failed"))
    };
    let (manifest, lock, changelog) = (
        read("Cargo.toml")?,
        read("Cargo.lock")?,
        read("CHANGELOG.md")?,
    );

    let current = current(&manifest)?;
    let higher = |than: Version, file: &str| {
        ensure!(
            version > than,
            "{version} is not higher than {than}, the version in {file}"
        );
        Ok(())
    };
    higher(current, "Cargo.toml")?;
    let sections = changelog.lines().filter_map(|l| l.strip_prefix("## "));
    for section in sections.filter_map(|section| section.trim_end().parse().ok()) {
        higher(section, "CHANGELOG.md")?;
    }

    let changes = changes::read(&root.join(changes::FOLDER))?;
    ensure!(
        !changes.files.is_empty(),
        "There is nothing to release: {}/ has no changes",
        changes::FOLDER
    );
    let changelog = add_section(&changelog, version, &changes.notes);
    // Read back as `check` and `sign` will.
    let read = notes::section(&changelog, version)?;
    ensure!(read == changes.notes, "The notes do not read back the same");
    let manifest = set_version(&manifest, "[workspace.package]", current, version)
        .context("Cargo.toml has no version under [workspace.package]")?;
    let lock = set_lock(root, lock, current, version)?;

    let texts = [
        ("CHANGELOG.md", changelog),
        ("Cargo.toml", manifest),
        ("Cargo.lock", lock),
    ];
    write(root, &texts, &changes.files).context(
        "Stopped halfway. Go back with `git restore CHANGELOG.md Cargo.toml Cargo.lock changes` \
         (what you had not committed in them is lost), and prepare again",
    )
}

/// Writes `texts`, each a file in `root` and what it becomes, and removes the
/// files of the changes after that.
fn write(root: &Path, texts: &[(&str, String)], files: &[PathBuf]) -> Result<()> {
    for (name, text) in texts {
        std::fs::write(root.join(name), text).with_context(|| format!("Writing {name} failed"))?;
    }
    for file in files {
        std::fs::remove_file(file)
            .with_context(|| format!("Removing {} failed", changes::shown(file)))?;
    }
    Ok(())
}

/// The version of every crate here.
fn current(manifest: &str) -> Result<Version> {
    let (_, package) = manifest
        .split_once("[workspace.package]\n")
        .context("Cargo.toml has no [workspace.package]")?;
    package
        .lines()
        .take_while(|line| !line.starts_with('['))
        .find_map(|line| line.strip_prefix("version = \"")?.strip_suffix('"'))
        .context("Cargo.toml has no version under [workspace.package]")?
        .parse()
        .context("The version in Cargo.toml")
}

/// `changelog` with a section above those of the versions before it.
fn add_section(changelog: &str, version: Version, notes: &str) -> String {
    let at = if changelog.starts_with("## ") {
        0
    } else {
        changelog.find("\n## ").map_or(changelog.len(), |at| at + 1)
    };
    let (before, after) = changelog.split_at(at);
    format!("{before}## {version}\n\n{notes}\n\n{after}")
}

/// `text` with the first version after `start` changed from `old` to `new`.
/// `None` when that is not `old`, or is in another part.
fn set_version(text: &str, start: &str, old: Version, new: Version) -> Option<String> {
    const LINE: &str = "\nversion = \"";
    let from = text.find(start)? + start.len();
    let at = from + text[from..].find(LINE)? + LINE.len();
    let rest = text[at..].strip_prefix(&format!("{old}\"\n"))?;
    let other_part = text[from..at].contains("\n[");
    (!other_part).then(|| format!("{}{new}\"\n{rest}", &text[..at]))
}

/// `lock` with the version of each crate in `crates/`. They have the name of
/// their folder.
fn set_lock(root: &Path, mut lock: String, old: Version, new: Version) -> Result<String> {
    for entry in std::fs::read_dir(root.join("crates")).context("Reading crates/ failed")? {
        let name = entry?.file_name();
        let name = name.to_string_lossy();
        if name.starts_with('.') {
            continue;
        }
        let start = format!("[[package]]\nname = \"{name}\"");
        lock = set_version(&lock, &start, old, new).with_context(|| {
            format!("Cargo.lock does not have {name} {old}. Run `cargo check --workspace` first")
        })?;
    }
    Ok(lock)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::testing::TempDir;

    const MANIFEST: &str = "[workspace]\nmembers = [\"crates/*\"]\n\n[workspace.package]\n\
                            # Ours.\nversion = \"0.11.1\"\nedition = \"2024\"\n\n\
                            [workspace.dependencies]\nother = { version = \"0.11.1\" }\n";
    const LOCK: &str = "version = 4\n\n\
                        [[package]]\nname = \"cosmic-text\"\nversion = \"0.11.1\"\n\n\
                        [[package]]\nname = \"datadam\"\nversion = \"0.11.1\"\ndependencies = [\n \"datadam-core\",\n]\n\n\
                        [[package]]\nname = \"datadam-core\"\nversion = \"0.11.1\"\n\n\
                        [[package]]\nname = \"other\"\nversion = \"0.11.1\"\nsource = \"registry\"\n";
    const CHANGELOG: &str =
        "# Changelog\n\nIntro\n\n## 0.11.1\n\n- Old.\n\n## 0.11.0\n\n- Older.\n";

    /// A checkout with these files in `changes/`.
    fn checkout(changes: &[(&str, &str)]) -> TempDir {
        let dir = TempDir::new();
        for folder in ["changes", "crates/datadam", "crates/datadam-core"] {
            std::fs::create_dir_all(dir.path().join(folder)).unwrap();
        }
        write(&dir, "Cargo.toml", MANIFEST);
        write(&dir, "Cargo.lock", LOCK);
        write(&dir, "CHANGELOG.md", CHANGELOG);
        write(&dir, "changes/README.md", "About this folder\n");
        for (name, text) in changes {
            write(&dir, &format!("changes/{name}"), text);
        }
        dir
    }

    fn write(dir: &TempDir, name: &str, text: &str) {
        std::fs::write(dir.path().join(name), text).unwrap();
    }

    fn text(dir: &TempDir, name: &str) -> String {
        std::fs::read_to_string(dir.path().join(name)).unwrap()
    }

    fn files(dir: &TempDir) -> BTreeMap<PathBuf, String> {
        let list = |folder: PathBuf| {
            std::fs::read_dir(folder)
                .unwrap()
                .map(|e| e.unwrap().path())
        };
        list(dir.path().into())
            .chain(list(dir.path().join("changes")))
            .filter(|path| path.is_file())
            .map(|path| (path.clone(), std::fs::read_to_string(path).unwrap()))
            .collect()
    }

    fn version(text: &str) -> Version {
        text.parse().unwrap()
    }

    #[test]
    fn a_version_gets_the_changes_and_the_files_go() {
        let dir = checkout(&[
            ("33.md", "- New.\n"),
            ("7.md", "- Seven. (by Tim Fennis)\n"),
        ]);
        prepare(dir.path(), version("0.12.0")).unwrap();

        assert_eq!(
            text(&dir, "CHANGELOG.md"),
            "# Changelog\n\nIntro\n\n## 0.12.0\n\n- Seven. (by Tim Fennis)\n- New.\n\n\
             ## 0.11.1\n\n- Old.\n\n## 0.11.0\n\n- Older.\n"
        );
        // Only our own version, and not one that happens to be the same.
        let ours = "version = \"0.11.1\"\nedition";
        assert_eq!(
            text(&dir, "Cargo.toml"),
            MANIFEST.replace(ours, "version = \"0.12.0\"\nedition")
        );
        let lock = ["datadam", "datadam-core"]
            .iter()
            .fold(LOCK.to_string(), |lock, name| {
                let line = |version: &str| format!("name = \"{name}\"\nversion = \"{version}\"");
                lock.replace(&line("0.11.1"), &line("0.12.0"))
            });
        assert_eq!(text(&dir, "Cargo.lock"), lock);
        assert_eq!(lock.matches("0.12.0").count(), 2);

        let left: Vec<_> = std::fs::read_dir(dir.path().join("changes"))
            .unwrap()
            .collect();
        assert_eq!(left.len(), 1, "README.md stays: {left:?}");
    }

    #[test]
    fn what_cannot_be_released_changes_nothing() {
        let good = [("33.md", "- New.\n")];
        let long = format!("- {}.\n", "é".repeat(8000));
        for (dir, next, why) in [
            (checkout(&[]), "0.12.0", "nothing to release"),
            (checkout(&good), "0.11.1", "not higher than 0.11.1"),
            (checkout(&good), "0.9.9", "not higher than 0.11.1"),
            (checkout(&[("33.md", "New\n")]), "0.12.0", "changes/33.md"),
            (
                checkout(&[("33.txt", "- New.\n")]),
                "0.12.0",
                "changes/33.txt",
            ),
            (checkout(&[("33.md", &long)]), "0.12.0", "at most 8000"),
        ] {
            let before = files(&dir);
            let problem = format!("{:#}", prepare(dir.path(), version(next)).unwrap_err());
            assert!(problem.contains(why), "{problem}");
            assert!(files(&dir) == before, "{why}: something was changed");
        }
    }

    #[test]
    fn a_stop_halfway_says_how_to_go_back() {
        let dir = checkout(&[("33.md", "- New.\n")]);
        let lock = dir.path().join("Cargo.lock");
        let mut only_read = std::fs::metadata(&lock).unwrap().permissions();
        only_read.set_readonly(true);
        std::fs::set_permissions(&lock, only_read).unwrap();

        let problem = format!("{:#}", prepare(dir.path(), version("0.12.0")).unwrap_err());
        assert!(text(&dir, "CHANGELOG.md").contains("## 0.12.0"));
        let back = "`git restore CHANGELOG.md Cargo.toml Cargo.lock changes`";
        for part in [back, "Writing Cargo.lock failed"] {
            assert!(problem.contains(part), "{problem}");
        }
    }

    #[test]
    fn files_that_are_not_as_expected_are_left_alone() {
        for (name, from, to, why) in [
            // Written by hand already, for this version or a later one.
            (
                "CHANGELOG.md",
                "## 0.11.1",
                "## 0.12.0",
                "not higher than 0.12.0",
            ),
            (
                "CHANGELOG.md",
                "## 0.11.1",
                "## 0.13.0",
                "not higher than 0.13.0",
            ),
            (
                "Cargo.toml",
                "version = \"0.11.1\"\nedition",
                "edition",
                "Cargo.toml",
            ),
            (
                "Cargo.lock",
                "name = \"datadam-core\"",
                "name = \"x\"",
                "datadam-core",
            ),
            (
                "Cargo.lock",
                "name = \"datadam\"\nversion = \"0.11.1\"",
                "name = \"datadam\"\nversion = \"0.11.0\"",
                "datadam",
            ),
        ] {
            let dir = checkout(&[("33.md", "- New.\n")]);
            let old = text(&dir, name);
            assert!(old.contains(from));
            write(&dir, name, &old.replace(from, to));
            let before = files(&dir);
            let problem = format!("{:#}", prepare(dir.path(), version("0.12.0")).unwrap_err());
            assert!(problem.contains(why), "{problem}");
            assert!(files(&dir) == before, "{why}: something was changed");
        }
    }

    /// The notes of a version are what they were when it was written by hand.
    #[test]
    fn the_same_text_gives_the_same_notes() {
        let real = crate::changelog().unwrap();
        for old in ["0.11.1", "0.10.0", "0.9.0", "0.8.1"] {
            let by_hand = notes::section(&real, version(old)).unwrap();
            let changes: Vec<_> = by_hand
                .lines()
                .enumerate()
                .map(|(n, line)| (format!("{}.md", n + 1), format!("{line}\n")))
                .collect();
            let changes: Vec<_> = changes
                .iter()
                .map(|(n, t)| (n.as_str(), t.as_str()))
                .collect();
            let dir = checkout(&changes);
            prepare(dir.path(), version("0.12.0")).unwrap();
            let made = notes::section(&text(&dir, "CHANGELOG.md"), version("0.12.0")).unwrap();
            assert_eq!(made, by_hand);
        }
    }

    /// Everything but the text of a change, on a copy of the real files.
    #[test]
    fn the_files_of_this_repo_are_as_expected() {
        let dir = checkout(&[("1.md", "- New.\n")]);
        let root = crate::root();
        for name in ["Cargo.toml", "Cargo.lock", "CHANGELOG.md"] {
            std::fs::copy(root.join(name), dir.path().join(name)).unwrap();
        }
        for entry in std::fs::read_dir(root.join("crates")).unwrap().flatten() {
            std::fs::create_dir_all(dir.path().join("crates").join(entry.file_name())).unwrap();
        }
        let crates = std::fs::read_dir(dir.path().join("crates"))
            .unwrap()
            .count();
        prepare(dir.path(), version("999.0.0")).unwrap();
        let count = |name: &str| {
            text(&dir, name)
                .matches("\nversion = \"999.0.0\"\n")
                .count()
        };
        assert_eq!((count("Cargo.toml"), count("Cargo.lock")), (1, crates));
    }
}
