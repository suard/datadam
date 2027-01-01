//! The crate of the app depends on the adapters, because `main.rs` picks them. So
//! the compiler lets every other file use them too: this test does not.
//!
//! A program of its own: it only reads the source, and needs no window.

use std::path::Path;

#[test]
#[expect(clippy::disallowed_methods, reason = "a test reads the source")]
fn only_main_names_the_adapters() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let main = src.join("main.rs");
    let mut left = vec![src];
    let mut files = 0;
    while let Some(path) = left.pop() {
        if path.is_dir() {
            left.extend(path.read_dir().unwrap().map(|entry| entry.unwrap().path()));
        } else if path.extension().is_some_and(|e| e == "rs") && path != main {
            files += 1;
            let code = std::fs::read_to_string(&path).unwrap();
            // Every file may use these two crates of the workspace.
            let other = code
                .replace("datadam_core", "")
                .replace("datadam_worker", "");
            let line = other.lines().find(|line| line.contains("datadam_"));
            assert_eq!(line, None, "{}: ask the worker instead", path.display());
        }
    }
    assert!(files > 50, "the folder is not where it was");
}
