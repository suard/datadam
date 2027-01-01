//! The crates that are in the app, and their license texts. A crate that is
//! published without one has its text in the folder `licenses/`.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context as _, Result, bail, ensure};
use serde_json::Value;

use super::{Part, Text};

/// What a release is built for.
pub(super) const TARGET: &str = "aarch64-apple-darwin";

/// The folder with the texts that crates leave out.
const FOLDER: &str = "licenses";

/// Each real license is longer than this, in characters. A shorter file only
/// says which licenses there are.
const SHORTEST: usize = 600;

/// A crate of others in the app.
struct Crate {
    name: String,
    version: String,
    license: String,
    /// Whether it comes from crates.io. If not, it is in `vendor/`.
    published: bool,
    repository: String,
    /// The license of the crate itself.
    own: Vec<Text>,
    /// Those of code that it took over from others.
    taken: Vec<Text>,
}

impl Crate {
    fn has_text(&self) -> bool {
        self.own.iter().any(|Text(text)| text.len() >= SHORTEST)
    }

    /// Where its source is. The MPL asks to tell it, for the others it is nice
    /// to know.
    fn from(&self) -> String {
        let Crate { name, version, .. } = self;
        let changed = if self.published {
            ""
        } else {
            ", with changes by Datadam"
        };
        format!("Source: https://crates.io/crates/{name}/{version}{changed}")
    }
}

/// A folder in `licenses/`: the texts of one repository.
struct Found {
    /// `licenses/lyon`.
    folder: String,
    crates: Vec<String>,
    /// What the file in the app says with each of the crates.
    about: Vec<String>,
    texts: Vec<Text>,
}

pub(super) fn parts(root: &Path) -> Result<Vec<Part>> {
    let crates = in_app(root)?;
    let found = found(&root.join(FOLDER))?;
    let problems = problems(&crates, &found);
    ensure!(problems.is_empty(), "{}", problems.join("\n"));
    let part = |mut each: Crate| {
        let mut about = vec![each.from()];
        if !each.has_text()
            && let Some(found) = found.iter().find(|found| found.crates.contains(&each.name))
        {
            about.extend(found.about.iter().cloned());
            each.own.extend(found.texts.iter().cloned());
        }
        each.own.append(&mut each.taken);
        Part {
            name: format!("{} {}", each.name, each.version),
            license: each.license,
            about,
            texts: each.own,
        }
    };
    Ok(crates.into_iter().map(part).collect())
}

/// What has to change in the folder `licenses/`.
fn problems(crates: &[Crate], found: &[Found]) -> Vec<String> {
    let mut problems = Vec::new();
    let mut needed: BTreeMap<&str, Vec<&Crate>> = BTreeMap::new();
    for each in crates.iter().filter(|each| !each.has_text()) {
        needed.entry(&each.name).or_default().push(each);
    }
    let mut seen = HashSet::new();
    for Found { folder, crates, .. } in found {
        for name in crates {
            if !seen.insert(name.as_str()) {
                problems.push(format!("{name} is in {folder} and in another folder"));
            } else if !needed.contains_key(name.as_str()) {
                problems.push(format!(
                    "{folder} is for {name}, which is not in the app any more or has a license \
                     text of its own now. Remove it from {folder}/about.txt, and the folder when \
                     it is for no other crate"
                ));
            }
        }
    }
    for each in needed.values().flatten() {
        if !seen.contains(each.name.as_str()) {
            problems.push(format!(
                "{} {} ({}) has no license text. Take it from {} and add it to {FOLDER}/, as \
                 {FOLDER}/README.md tells",
                each.name, each.version, each.license, each.repository
            ));
        }
    }
    problems
}

/// The crates of others that the app is built from, and what is published with
/// them. With the macros, which leave code of their own in the app. Without
/// what only runs while building.
fn in_app(root: &Path) -> Result<Vec<Crate>> {
    let cargo = |args: &[&str]| {
        let program = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
        let mut command = Command::new(program);
        command.args(args).arg("--locked").current_dir(root);
        if cfg!(test) {
            // No test uses the internet.
            command.arg("--offline");
        }
        output(&mut command).context(
            "Reading which crates are in the app failed. When one is not downloaded yet, \
                 `cargo fetch --locked` does that",
        )
    };
    // What cargo builds. `metadata` has no such list: it also has the crates
    // that no feature of ours turns on.
    let tree = cargo(&[
        "tree",
        "--package",
        "datadam",
        "--edges",
        "normal",
        "--target",
        TARGET,
        "--prefix",
        "none",
        "--format",
        "{p}",
    ])?;
    let built: BTreeSet<(&str, &str)> = tree
        .lines()
        .filter_map(|line| {
            let mut words = line.split(' ');
            Some((words.next()?, words.next()?.strip_prefix('v')?))
        })
        .collect();
    let metadata = cargo(&[
        "metadata",
        "--format-version",
        "1",
        "--filter-platform",
        TARGET,
    ])?;
    let metadata: Value =
        serde_json::from_str(&metadata).context("Reading cargo metadata failed")?;
    let list = |key: &str| metadata[key].as_array().cloned().unwrap_or_default();
    let ours = list("workspace_members");

    let mut crates = Vec::new();
    let mut known = BTreeSet::new();
    let packages = list("packages");
    for package in &packages {
        let text = |key: &str| package[key].as_str().unwrap_or_default();
        let id = (text("name"), text("version"));
        if !built.contains(&id) {
            continue;
        }
        known.insert(id);
        if ours.contains(&package["id"]) {
            continue;
        }
        let dir = Path::new(text("manifest_path"))
            .parent()
            .context("A crate without a folder")?;
        let (own, taken) = texts(dir)?;
        crates.push(Crate {
            name: id.0.to_owned(),
            version: id.1.to_owned(),
            license: text("license").to_owned(),
            published: !package["source"].is_null(),
            repository: text("repository").to_owned(),
            own,
            taken,
        });
    }
    let missing: Vec<_> = built.difference(&known).collect();
    ensure!(
        missing.is_empty() && !crates.is_empty(),
        "cargo tree and cargo metadata do not agree: {missing:?}"
    );
    Ok(crates)
}

/// The license files of the crate in `dir`, and then those of code of others
/// that it took over, which are deeper in it.
fn texts(dir: &Path) -> Result<(Vec<Text>, Vec<Text>)> {
    let mut files = Vec::new();
    look_in(dir, &mut files)?;
    let (own, taken): (Vec<_>, Vec<_>) = files.into_iter().partition(|file| {
        let place = file.parent();
        place == Some(dir)
            || place.is_some_and(|place| place.parent() == Some(dir) && has_licenses(place))
    });
    let read = |files: Vec<PathBuf>| -> Result<Vec<Text>> {
        files.iter().map(|file| Text::read(file)).collect()
    };
    Ok((read(own)?, read(taken)?))
}

/// Whether all files in `dir` are licenses, by its name.
fn has_licenses(dir: &Path) -> bool {
    dir.file_name().is_some_and(|name| {
        name.eq_ignore_ascii_case("licenses") || name.eq_ignore_ascii_case("licences")
    })
}

fn look_in(dir: &Path, files: &mut Vec<PathBuf>) -> Result<()> {
    // Nothing in these is built into the app.
    const LEFT_OUT: [&str; 8] = [
        "tests", "test", "benches", "examples", "scripts", "docs", "fuzz", "target",
    ];
    for name in names(dir)? {
        let path = dir.join(&name);
        // Not through a link, which can lead to anywhere.
        let kind = path.symlink_metadata()?.file_type();
        if kind.is_dir() && !name.starts_with('.') && !LEFT_OUT.contains(&&*name) {
            look_in(&path, files)?;
        } else if kind.is_file() && (has_licenses(dir) || is_license(&name)) {
            files.push(path);
        }
    }
    Ok(())
}

/// Whether a file with this name has a license, or names that go with one.
fn is_license(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    let code = [".rs", ".toml", ".json", ".html", ".py", ".sh", ".c", ".h"];
    // Anywhere in it, for `DRUID_LICENSE`.
    let has = ["license", "licence"];
    let starts = [
        "copying",
        "copyright",
        "notice",
        "authors",
        "attribution",
        "third_party",
        "third-party",
        "thirdparty",
    ];
    (has.iter().any(|word| name.contains(word)) || starts.iter().any(|word| name.starts_with(word)))
        && !code.iter().any(|end| name.ends_with(end))
}

/// Reads the folder `licenses/`.
fn found(dir: &Path) -> Result<Vec<Found>> {
    let folders = names(dir)?;
    let folders = folders.iter().filter(|name| dir.join(name).is_dir());
    folders
        .map(|name| read_found(&dir.join(name), name))
        .collect()
}

fn read_found(dir: &Path, name: &str) -> Result<Found> {
    const ABOUT: &str = "about.txt";
    let folder = format!("{FOLDER}/{name}");
    let about = dir.join(ABOUT);
    let about = std::fs::read_to_string(&about)
        .with_context(|| format!("Reading {} failed", about.display()))?;
    let (mut crates, mut notes) = (Vec::new(), Vec::new());
    let (mut address, mut commits) = (None, 0);
    for line in about.lines().filter(|line| !line.trim().is_empty()) {
        match line.split_once(": ") {
            Some(("Crates", names)) => crates.extend(names.split(", ").map(str::to_owned)),
            Some(("Address", at)) => address = Some(at),
            Some(("Commit", _)) => commits += 1,
            Some(("Note", _)) => notes.push(line.to_owned()),
            Some(("Standard text", _)) => {}
            _ => bail!("{folder}/{ABOUT} has a line that means nothing: {line}"),
        }
    }
    let address = address.with_context(|| format!("{folder}/{ABOUT} has no Address"))?;
    ensure!(
        commits > 0 && !crates.is_empty(),
        "{folder}/{ABOUT} needs the crates and the commit"
    );
    let files = names(dir)?;
    let texts: Vec<Text> = files
        .iter()
        .filter(|file| *file != ABOUT)
        .map(|file| Text::read(&dir.join(file)))
        .collect::<Result<_>>()?;
    ensure!(
        texts.iter().any(|Text(text)| text.len() >= SHORTEST),
        "{folder} has no license text"
    );
    let mut about = vec![format!("License text from: {address}")];
    about.extend(notes);
    Ok(Found {
        folder,
        crates,
        about,
        texts,
    })
}

/// The names of what is in `dir`, in order.
pub(super) fn names(dir: &Path) -> Result<Vec<String>> {
    let read = || -> std::io::Result<Vec<String>> {
        std::fs::read_dir(dir)?
            .map(|entry| Ok(entry?.file_name().to_string_lossy().into_owned()))
            .collect()
    };
    let mut names = read().with_context(|| format!("Reading {} failed", dir.display()))?;
    names.sort();
    Ok(names)
}

/// Runs a program of Rust, and gives what it wrote.
pub(super) fn output(command: &mut Command) -> Result<String> {
    let program = command.get_program().to_string_lossy().into_owned();
    let output = command
        .output()
        .with_context(|| format!("Starting {program} failed"))?;
    ensure!(
        output.status.success(),
        "{program} failed ({}): {}",
        output.status,
        String::from_utf8_lossy(&output.stderr).trim()
    );
    String::from_utf8(output.stdout).with_context(|| format!("{program} wrote no text"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TempDir;

    /// The check of every crate in the app.
    #[test]
    fn each_crate_in_the_app_has_its_license_text() {
        let root = crate::root();
        let crates = in_app(&root).unwrap();
        let problems = problems(&crates, &found(&root.join(FOLDER)).unwrap());
        assert!(problems.is_empty(), "\n\n{}\n", problems.join("\n\n"));

        let names: Vec<&str> = crates.iter().map(|each| &*each.name).collect();
        for name in ["iced", "cosmic-text", "objc2", "option-ext", "serde_derive"] {
            assert!(names.contains(&name), "{name} is in the app");
        }
        for name in ["datadam", "datadam-core", "iced_test", "wayland-client"] {
            assert!(!names.contains(&name), "{name} is not of others in the app");
        }
    }

    #[test]
    fn what_the_licenses_ask_for_is_told() {
        let parts = parts(&crate::root()).unwrap();
        let part = |name: &str| {
            let start = format!("{name} ");
            parts.iter().find(|p| p.name.starts_with(&start)).unwrap()
        };
        let has = |name: &str, text: &str| {
            let has = part(name).texts.iter().any(|Text(t)| t.contains(text));
            assert!(has, "{name} has {text:?}");
        };
        let mpl = part("option-ext");
        assert_eq!(mpl.license, "MPL-2.0");
        assert!(mpl.about[0].starts_with("Source: https://crates.io/crates/option-ext/"));
        has("option-ext", "Mozilla Public License");
        has("webpki-roots", "Community Data License Agreement");
        has("regex-syntax", "UNICODE");
        // Code that they took over from others.
        has("glam", "Copyright (c) 2005 - G-Truc Creation");
        has("security-framework", "APPLE PUBLIC SOURCE LICENSE");
        has("iced_core", "Apache License");
        has("iced_core", "Copyright 2019 H");
        has("malloc_buf", "Copyright (c) 2020 Steven Sheldon");
        let ours = part("cosmic-text");
        assert!(ours.about[0].ends_with("with changes by Datadam"));
        let without = part("block");
        assert!(without.about[2].starts_with("Note: The repository has no text"));
        has(
            "block",
            "The authors, as they are in Cargo.toml: Steven Sheldon",
        );
    }

    fn a_crate(name: &str, text: &str) -> Crate {
        Crate {
            name: name.into(),
            version: "1.2.3".into(),
            license: "MIT".into(),
            published: true,
            repository: format!("https://example.test/{name}"),
            own: vec![Text::new(text)],
            taken: Vec::new(),
        }
    }

    fn a_folder(name: &str, crates: &[&str]) -> Found {
        Found {
            folder: format!("licenses/{name}"),
            crates: crates.iter().map(|&name| name.to_owned()).collect(),
            about: Vec::new(),
            texts: Vec::new(),
        }
    }

    #[test]
    fn a_problem_names_the_crate_and_what_to_do() {
        let long = "x".repeat(SHORTEST);
        let crates = [a_crate("a", "MIT OR Apache-2.0"), a_crate("b", &long)];
        assert!(problems(&crates, &[a_folder("f", &["a"])]).is_empty());

        let missing = problems(&crates, &[]);
        assert_eq!(
            missing,
            [
                "a 1.2.3 (MIT) has no license text. Take it from https://example.test/a and add it \
              to licenses/, as licenses/README.md tells"
            ]
        );
        for old in ["b", "gone"] {
            let left = problems(&crates, &[a_folder("f", &["a", old])]);
            assert_eq!(left.len(), 1, "{left:?}");
            assert!(left[0].starts_with(&format!("licenses/f is for {old}, which is not")));
            assert!(left[0].contains("Remove it from licenses/f/about.txt"));
        }
        let twice = problems(&crates, &[a_folder("f", &["a"]), a_folder("g", &["a"])]);
        assert_eq!(twice, ["a is in licenses/g and in another folder"]);
    }

    #[test]
    fn the_files_of_a_crate_are_found_by_their_names() {
        for name in [
            "LICENSE",
            "license-mit",
            "COPYING.txt",
            "UNLICENSE",
            "NOTICE.md",
            "AUTHORS",
            "ATTRIBUTION.md",
            "THIRD_PARTY",
            "third-party.txt",
            "DRUID_LICENSE",
        ] {
            assert!(is_license(name), "{name}");
        }
        for name in ["license.rs", "README.md", "licenses.toml", "Cargo.toml"] {
            assert!(!is_license(name), "{name}");
        }
        let dir = TempDir::new();
        let write = |path: &str| {
            let path = dir.path().join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, path.to_string_lossy().as_bytes()).unwrap();
        };
        for path in [
            "LICENSE",
            "LICENSES/MIT.txt",
            "src/taken/LICENSE",
            "tests/LICENSE",
            "src/a.rs",
        ] {
            write(path);
        }
        let (own, taken) = texts(dir.path()).unwrap();
        assert_eq!(own.len(), 2, "{own:?}");
        let [Text(taken)] = &taken[..] else {
            panic!("{taken:?}")
        };
        assert!(taken.ends_with("src/taken/LICENSE"));
    }

    #[test]
    fn about_txt_needs_an_address_and_a_commit() {
        let dir = TempDir::new();
        let read = |about: &str| {
            std::fs::write(dir.path().join("about.txt"), about).unwrap();
            std::fs::write(dir.path().join("LICENSE"), "x".repeat(SHORTEST)).unwrap();
            read_found(dir.path(), "f").map_err(|e| e.to_string())
        };
        let whole = "Crates: a, b\nAddress: https://example.test\nCommit: 12ab\nNote: Old.\n";
        let found = read(whole).unwrap();
        assert_eq!(found.crates, ["a", "b"]);
        assert_eq!(
            found.about,
            ["License text from: https://example.test", "Note: Old."]
        );
        for (part, without) in [
            ("Commit: 12ab\n", "commit"),
            ("Address: https://example.test\n", "Address"),
        ] {
            let error = read(&whole.replace(part, "")).err().unwrap();
            assert!(error.contains(without), "{error}");
        }
        assert!(read("Crate: a\n").err().unwrap().contains("Crate: a"));
    }
}
