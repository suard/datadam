//! The real calls of macOS, on a keychain file in a temporary folder. The
//! user's own keychain is never opened, and macOS may not ask anything: a
//! question is an error here.
#![cfg(target_os = "macos")]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use datadam_core::error::SecretError;
use datadam_core::ports::SecretStore as _;
use datadam_infra::password_store::KeychainItems;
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

fn read(keychain: &MacKeychain, account: &str) -> Result<Option<String>, SecretError> {
    let item = keychain.find(account)?;
    item.map(|item| item.read()).transpose()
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
    assert!(read(&keychain, "connection-1").is_err());
    keychain.remove("connection-1").unwrap();
    assert_eq!(keychain.exists("connection-1"), Ok(false));
    assert_eq!(read(&keychain, "connection-1"), Ok(None));
    keychain.remove("connection-1").unwrap();

    // Ours, also in place of theirs.
    add("passwords-key");
    for text in ["one", "twö"] {
        keychain.write("passwords-key", text).unwrap();
        assert_eq!(read(&keychain, "passwords-key"), Ok(Some(text.into())));
    }
    keychain.remove("passwords-key").unwrap();

    // An item that was found stays that one item, also when another program
    // makes a new one with the same name within the same second.
    let theirs = |args: &[&str]| {
        let item = ["-s", "dev.datadam.datadam", "-a", "connection-1"];
        security(&dir.0, &[args, &item[..], &[path]].concat());
    };
    let text = || {
        let args = ["find-generic-password", "-s", "dev.datadam.datadam"];
        let mut command = Command::new("/usr/bin/security");
        let command = command.args(args).args(["-a", "connection-1", "-w", path]);
        run(command.env("HOME", &dir.0)).trim_end().to_owned()
    };
    add("connection-1");
    let found = keychain.find("connection-1").unwrap().unwrap();
    assert_eq!(found.is_current(), Ok(true));
    theirs(&["delete-generic-password"]);
    assert_eq!(found.is_current(), Ok(false));
    for _ in 0..5 {
        add("connection-1");
        assert_eq!(found.is_current(), Ok(false));
        assert_eq!(found.remove(), Ok(()));
        assert_eq!(text(), "theirs", "the new one stays");
        theirs(&["delete-generic-password"]);
    }
    add("connection-1");
    // macOS still gives the old one here, and that is not passed on.
    assert!(keychain.find("connection-1").is_err());
    drop(found);
    let found = keychain.find("connection-1").unwrap().unwrap();
    // The same when it is changed in place.
    theirs(&["add-generic-password", "-U", "-w", "changed"]);
    assert_eq!(found.is_current(), Ok(false));
    assert_eq!(found.remove(), Ok(()));
    assert_eq!(text(), "changed");
    drop(found);
    // Locking in between changes nothing.
    let found = keychain.find("connection-1").unwrap().unwrap();
    security(&dir.0, &["lock-keychain", path]);
    security(&dir.0, &["unlock-keychain", "-p", "test", path]);
    assert_eq!(found.is_current(), Ok(true));
    assert_eq!(found.remove(), Ok(()));
    drop(found);
    assert_eq!(keychain.exists("connection-1"), Ok(false));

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
    assert!(read(&keychain, "passwords-key").is_err());
    assert!(matches!(
        start().set(3, "x"),
        Err(SecretError::Unavailable(_))
    ));
    let missing = MacKeychain::at(dir.0.join("missing.keychain-db"));
    assert!(missing.exists("passwords-key").is_err());
    assert!(read(&missing, "passwords-key").is_err());
    assert!(missing.write("passwords-key", "x").is_err());

    assert_eq!(users_keychains(), before);
}
