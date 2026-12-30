//! The real calls of macOS, on a keychain file in a temporary folder. The
//! user's own keychain is never opened, and macOS may not ask anything: a
//! question is an error here.
#![cfg(target_os = "macos")]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use datadam_core::error::SecretError;
use datadam_core::ports::SecretStore as _;
use datadam_infra::password_store::KeychainItems as _;
use datadam_infra::{EncryptedStore, MacKeychain};
use security_framework::os::macos::keychain::SecKeychain;

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        let name = format!("datadam-keychain-{}", std::process::id());
        let dir = std::env::temp_dir().join(name);
        std::fs::create_dir(&dir).unwrap();
        // `security` keeps the search list here.
        std::fs::create_dir_all(dir.join("Library/Preferences")).unwrap();
        Self(dir.canonicalize().unwrap())
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn run(command: &mut Command) -> String {
    let output = command.output().unwrap();
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{command:?}: {error}");
    String::from_utf8(output.stdout).unwrap()
}

/// Runs `security`, which to macOS is another program than this test. It gets
/// a home of its own, because it changes the search list of its home.
fn security(home: &Path, args: &[&str]) {
    let mut command = Command::new("/usr/bin/security");
    run(command.args(args).env("HOME", home));
}

/// The names of the user's keychains. This opens none of them.
fn users_keychains() -> [String; 2] {
    ["list-keychains", "default-keychain"]
        .map(|list| run(Command::new("/usr/bin/security").args([list, "-d", "user"])))
}

// One test, because the switch for questions is for the whole process.
#[test]
fn items_of_another_program_go_without_a_question() {
    let _no_questions = SecKeychain::disable_user_interaction().unwrap();
    let before = users_keychains();
    let dir = TempDir::new();
    let file = dir.0.join("test.keychain-db");
    let path = file.to_str().unwrap();
    security(&dir.0, &["create-keychain", "-p", "test", path]);
    let add = |account: &str| {
        let service = "dev.datadam.datadam";
        let item = ["-s", service, "-a", account, "-w", "theirs", path];
        security(&dir.0, &[&["add-generic-password"], &item[..]].concat());
    };
    add("connection-1");
    let keychain = MacKeychain::at(file.clone());

    // Theirs: seen and removed, but not read.
    assert_eq!(keychain.exists("connection-1"), Ok(true));
    assert_eq!(keychain.exists("connection-2"), Ok(false));
    assert!(keychain.read("connection-1").is_err());
    keychain.remove("connection-1").unwrap();
    assert_eq!(keychain.exists("connection-1"), Ok(false));
    assert_eq!(keychain.read("connection-1"), Ok(None));
    keychain.remove("connection-1").unwrap();

    // Ours, also in place of theirs.
    add("passwords-key");
    for text in ["one", "twö"] {
        keychain.write("passwords-key", text).unwrap();
        assert_eq!(keychain.read("passwords-key"), Ok(Some(text.into())));
    }
    keychain.remove("passwords-key").unwrap();

    // The store on top of it.
    let start = || {
        let items = Arc::new(MacKeychain::at(file.clone()));
        EncryptedStore::at(Some(dir.0.join("passwords.json")), items)
    };
    add("connection-1");
    assert!(start().get(1).is_err(), "refused, so not none");
    assert_eq!(keychain.exists("connection-1"), Ok(true));
    start().set(1, "ours").unwrap();
    assert_eq!(keychain.exists("connection-1"), Ok(false));
    assert_eq!(start().get(1), Ok(Some("ours".into())));
    add("connection-2");
    start().delete(2).unwrap();
    assert_eq!(start().get(2), Ok(None));

    // A locked or missing keychain is an error, never "there is none".
    security(&dir.0, &["lock-keychain", path]);
    assert!(keychain.read("passwords-key").is_err());
    assert!(matches!(
        start().set(3, "x"),
        Err(SecretError::Unavailable(_))
    ));
    let missing = MacKeychain::at(dir.0.join("missing.keychain-db"));
    assert!(missing.exists("passwords-key").is_err());
    assert!(missing.read("passwords-key").is_err());
    assert!(missing.write("passwords-key", "x").is_err());

    assert_eq!(users_keychains(), before);
}
