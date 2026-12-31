//! The crate of the app depends on the adapters, because `main.rs` picks them. So
//! the compiler lets every other file use them too: this test does not.

use std::path::{Path, PathBuf};

/// The crates of the workspace that the app may use in every file.
const FOR_ALL: [&str; 2] = ["datadam_core", "datadam_worker"];

/// The names in `code` that start with `datadam_`, with the number of their line.
fn crates_in(code: &str) -> Vec<(usize, String)> {
    let mut found = Vec::new();
    for (i, line) in code.lines().enumerate() {
        let words = line.split(|c: char| !c.is_alphanumeric() && c != '_');
        for word in words.filter(|word| word.starts_with("datadam_")) {
            found.push((i + 1, word.to_owned()));
        }
    }
    found
}

#[expect(clippy::disallowed_methods, reason = "a test reads the source")]
fn sources(folder: &Path, found: &mut Vec<(PathBuf, String)>) {
    for entry in std::fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            sources(&path, found);
        } else if path.extension().is_some_and(|e| e == "rs") {
            let code = std::fs::read_to_string(&path).unwrap();
            found.push((path, code));
        }
    }
}

#[test]
fn only_main_names_the_adapters() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    sources(&folder, &mut files);
    let main = folder.join("main.rs");
    let (wiring, others): (Vec<_>, Vec<_>) = files.into_iter().partition(|(p, _)| *p == main);
    assert!(others.len() > 50, "the folder is not where it was");

    let mut wrong = Vec::new();
    for (path, code) in &others {
        for (line, name) in crates_in(code) {
            if !FOR_ALL.contains(&name.as_str()) {
                wrong.push(format!("{}:{line}: {name}", path.display()));
            }
        }
    }
    assert!(wrong.is_empty(), "ask the worker instead: {wrong:#?}");

    // It would see them.
    let named = crates_in(&wiring[0].1);
    for adapter in ["datadam_infra", "datadam_mysql", "datadam_postgres"] {
        assert!(named.iter().any(|(_, name)| name == adapter), "{adapter}");
    }
}
