# Single Keychain Key Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** After an update macOS asks for the keychain password once, not once per saved connection.

**Architecture:** One random key is one keychain item; passwords are encrypted with it in `passwords.json`. A new `SecretStore` adapter in `datadam-infra` does this on macOS and moves old items over one at a time. The app learns one new error, `Lost`.

**Tech Stack:** Rust 2024, `ring` (AES-256-GCM, `SystemRandom`), `base64`, `serde_json`, `security-framework` 3.7 (macOS), iced 0.14.

**Spec:** `docs/superpowers/specs/2026-12-30-single-keychain-key-design.md`

## Global Constraints

- macOS only; Windows and Linux keep `KeyringStore`. The new store compiles and its tests run on every system (CI is Linux); only the keychain calls are behind `cfg(target_os = "macos")`.
- Service `dev.datadam.datadam`; key account `passwords-key`; old items `connection-<id>`.
- `passwords.json`, `"version": 1`; lock file `passwords.lock`; set-aside file `passwords-unreadable.json`. All next to `connections.json`, for the owner only.
- AES-256-GCM, a new random 12-byte nonce at every write, additional data `datadam-password-v1:<connection id>`.
- No password or key in a log, an error, a `Debug` output or a file in readable form.
- `security-framework = "3.7"` as macOS-only dependency; the version in `Cargo.lock` does not change. No other new dependency.
- Tests never touch the login keychain, the keychain search list or the real config directory, and never show a question.

## Review Focus

- A file that is lost or damaged while connections still say "saved": ask, never connect with an empty password (Task 1, `a_lost_file_is_lost_not_empty`; Task 2, `testing_a_lost_password_asks_for_it`).
- The keychain refuses or is locked at the first save: no new key, nothing replaced (Task 1, `a_refusal_never_makes_a_key`).
- A connection deleted while the question is open: its password does not come back (Task 1, `a_removal_during_the_question_wins`).
- Back to 0.3.0, new password there, forward again: the new password is used (Task 1, `an_old_item_wins_over_the_file`).
- Several connections at once after an update: one keychain question, and no password question replaced by another (Task 1, `parallel_reads_ask_once`; Task 2, `a_second_question_does_not_replace_the_first`).

---

### Task 1: The encrypted store

**Files:**
- Create: `crates/datadam-infra/src/password_file.rs` (format, encryption, reading, writing, lock, setting aside)
- Create: `crates/datadam-infra/src/password_store.rs` (the `SecretStore`, the key, moving)
- Create: `crates/datadam-infra/src/keychain_items.rs` (macOS calls), `crates/datadam-infra/tests/keychain_items.rs`
- Modify: `crates/datadam-infra/src/{lib,private_file}.rs`, `crates/datadam-core/src/error.rs`, `crates/datadam/src/main.rs`, both `Cargo.toml`s, `README.md`

**Interfaces — produces:**

```rust
// datadam-core, SecretError; Task 2 adds the same three lines, so keep them exactly like this,
// after `Unavailable`:
    /// There was a saved password, but it can't be read anymore.
    #[error("The saved password can't be opened anymore; save it again in the connection's settings")]
    Lost,

// password_store.rs
/// Text items in a keychain, by account name.
pub trait KeychainItems: Send + Sync {
    /// Asks nothing.
    fn exists(&self, account: &str) -> Result<bool, SecretError>;
    /// May ask. `None` only when there certainly is no such item.
    fn read(&self, account: &str) -> Result<Option<String>, SecretError>;
    /// Makes the item, in place of one that is there. Asks nothing.
    fn write(&self, account: &str, text: &str) -> Result<(), SecretError>;
    /// Asks nothing; a missing item is fine. An item that is still there afterwards is an error.
    fn remove(&self, account: &str) -> Result<(), SecretError>;
}
pub struct EncryptedStore { /* .. */ }
impl EncryptedStore {
    pub fn at(path: Option<PathBuf>, items: Arc<dyn KeychainItems>) -> Self;
    #[cfg(target_os = "macos")]
    pub fn system() -> Self;
}
impl SecretStore for EncryptedStore { .. }

// keychain_items.rs (macOS)
pub struct MacKeychain { /* the user's default keychain, or one at a path */ }
impl MacKeychain { pub fn system() -> Self; pub fn at(path: PathBuf) -> Self; }
```

With `path` `None` every call gives `SecretError::Unavailable`.

**Decisions that the spec leaves open:**
- Text of the key item: `1:<key id>:<base64 of 32 bytes>`; the key id is 8 random bytes in hex. Anything else is malformed.
- Order in `set`: key, lock, read the file again, compare `key_id`. If it differs: let go of the lock, read the key again from the keychain once, and start again; if it then still differs the file is unusable and is set aside.
- A new file is `incomplete` when one was set aside, or when the key existed before the file did.
- "The latest request wins": every `get`, `set` and `delete` of an id takes a number when it starts; before writing, a `set` or a move checks under the lock that no later `set` or `delete` of that id has started. A `set` that lost this way returns `Ok(())`; a move still returns the password it read. Order between requests before they reach the store is as it is today.
- `delete` without a file only removes the old item.
- A file with a higher `version`: every call that needs it gives `SecretError::Other("A newer Datadam wrote the saved passwords")`; it is never written.
- `MacKeychain` uses `security-framework` for all four calls. `exists` and `remove` search with `load_refs(true)` and without data; `remove` calls `SecKeychainItem::delete` and searches again. `write` is `remove` and then add.
- `private_file::write` also syncs the folder after the rename (Unix).

- [ ] **Step 1: Failing tests for the file.** In `password_file.rs`: a round trip; two writes of one password differ in `nonce` and `data`; an entry moved to another id does not open; one changed byte does not open; the file holds neither the password nor its base64; mode `0600`; the JSON has exactly the fields of the spec; `null` survives a round trip.
- [ ] **Step 2: Run them, see them fail, implement, see them pass, commit.** `cargo test -p datadam-infra password_file`
- [ ] **Step 3: Failing tests for the store**, in `password_store.rs`, with a fake `KeychainItems` that counts reads ("questions") and can refuse, wait, or fail on a chosen call:
  - `saves_and_reads_back`, `the_key_is_read_once_in_a_run`, `starting_reads_nothing`
  - `parallel_reads_ask_once` (8 threads, reads == 1), `a_refusal_is_shared_and_the_next_try_asks_again`
  - `a_refusal_never_makes_a_key` (existing key text unchanged, file unchanged)
  - `an_old_item_moves` (same password, item gone, second read does not read the old item)
  - `a_move_that_stops_halfway_keeps_the_password` (fail at: key write, key read back, file write, item removal; each time `get` still gives the password and the old item is still there)
  - `an_old_item_wins_over_the_file`, `a_save_whose_old_item_stays_is_an_error`
  - `a_lost_file_is_lost_not_empty` (file removed; file damaged; damaged and another connection saved: each time `Err(Lost)` for the others)
  - `a_lost_key_is_lost`, `a_malformed_key_is_replaced_at_the_next_save`, `one_bad_entry_leaves_the_key_and_the_others`
  - `a_removed_password_stays_none_in_an_incomplete_file`, `removing_asks_nothing`
  - `a_removal_during_the_question_wins` (for `set` and for a move), `a_newer_file_is_left_alone` (bytes unchanged after get, set and delete)
  - `two_stores_on_one_file_lose_nothing` (two stores, many ids, in threads), `a_changed_key_is_read_again` (another store replaced key and file)
  - `errors_do_not_hold_the_password`
- [ ] **Step 4: Run them, see them fail, implement, see them pass, commit.** `cargo test -p datadam-infra password_store`
- [ ] **Step 5: The macOS calls, test first.** `tests/keychain_items.rs`, `#![cfg(target_os = "macos")]`, with a keychain file in a temporary folder. The `security` commands that make and fill it get a temporary `HOME`, because `create-keychain` changes the search list of the `HOME` it runs with. The test turns questions off for its own process (`SecKeychain::disable_user_interaction`), makes an item with `/usr/bin/security add-generic-password`, which is another program to macOS, and checks: `exists` is true, `read` is an error and not `None`, `remove` succeeds, `exists` is false, `read` is `None`; then our own `write` and `read`. It compares `security list-keychains` and `default-keychain` of the real `HOME` before and after.
- [ ] **Step 6: Use it.** `main.rs`: `EncryptedStore::system()` on macOS, `KeyringStore` elsewhere. Correct the comments that say where passwords live (`config_file.rs`, `keychain.rs`, `lib.rs`, the port). README: one question per update with *Always Allow*; passwords from before this version ask once more each; passwords are encrypted in `passwords.json` with a key in the keychain.
- [ ] **Step 7: Everything green, commit.** `cargo test --workspace`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo fmt --all --check`

### Task 2: What the app does

**Files:**
- Modify: `crates/datadam-core/src/error.rs` (the three lines above, exactly), `crates/datadam/src/worker.rs`, `crates/datadam/src/app/{mod,connections,responses,actions}.rs`, `crates/datadam/src/ui/{connection_dialog,updates}.rs`
- Test: `crates/datadam/tests/{connection_app,updates_app}.rs`, unit tests beside the code

**Interfaces — consumes:** `SecretError::Lost`. **Produces:** `Response::NeedPassword(ConnId, SecretError)`; `ConnectionDialog::new(cfg, is_new, password_lost: bool)`.

**Decisions:** `App` remembers the ids whose password is lost, from `NeedPassword(_, Lost)` until `PasswordSaved(id, Ok)` or the connection is deleted. In the dialog a lost password counts as not saved for the hint and for `SavedDialog::was_saving`, but Test without a typed password still asks the store, so it never tests with an empty password.

- [ ] **Step 1: Failing tests:**
  - `a_lost_password_is_asked_for` (reason text of `Lost`; nothing connects)
  - `saving_the_settings_stores_the_session_password_after_a_loss` (type it in the question, open settings, Save: the store has it), and without a loss still nothing is stored
  - `the_field_does_not_say_saved_after_a_loss`; after a save it says "Saved in keychain — leave empty to keep" again
  - `testing_a_lost_password_asks_for_it` (test result has "type the password to test", the connector was not called)
  - `a_second_question_does_not_replace_the_first`: two connections get `NeedPassword`: the first question stays with what was typed; the second connection is disconnected, what waited for it is told (`fail_waiting`), the log names it, and connecting it later asks. The same connection asking again does replace its own question. The same rule for a connection whose password is not saved.
  - the update strip says "After an update macOS may ask for your keychain password once." (the existing tests in `updates_app.rs` change with it)
- [ ] **Step 2: Run them, see them fail, implement, see them pass.** `cargo test -p datadam`
- [ ] **Step 3: Everything green, commit.** As Task 1, Step 7.

## After both

Merge, whole-branch review, QA in the real app with a temporary `HOME` and its own temporary login keychain, only in cases where macOS asks nothing. The number of real questions after a real update is checked by the human, as the spec says.
