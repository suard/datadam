# Passwords in the OS keychain

## Intent

Connection passwords are stored in plain text in `connections.json`. Anything
running as the user, backups and synced dotfiles can read them. Move them to
the operating system's credential store, so no readable password is written
to disk by Datadam.

## Decisions (agreed)

- Store: the `keyring` crate (v4, `v1` feature): macOS Keychain, Windows
  Credential Manager, Linux Secret Service over D-Bus via `zbus` (GNOME
  Keyring, KWallet on Plasma ≥ 5.97, KeePassXC). No extra system libraries.
- No keychain available (bare window manager, SSH, containers, WSL): do **not**
  fall back to plain text. The password is asked when connecting and kept in
  memory for the session only, with a notice saying why.
- Migration: on startup, plain-text passwords from the JSON move to the
  keychain. A password is removed from the JSON only after it was stored.
  Without a keychain the existing plain-text password stays (nothing is lost)
  until it can be moved; new or changed passwords are never written to the JSON.
- Per connection: "Save password" (default on). Off: asked on every connect
  (and kept for the session).
- Deleting a connection deletes its keychain entry.
- Also: write the config atomically with mode `0600` (dir `0700`); redact the
  password from `Debug`; warn when "Accept invalid certificates" is on.

## Design

- Keychain entry: service `dev.datadam.datadam`, account `connection-<id>`.
- `ConnectionConfig`:
  - `password: String` — `#[serde(skip)]`, in memory only (typed this session).
  - `legacy_password: Option<String>` — serde name `password`, only written
    while a plain-text password could not be migrated yet.
  - `save_password: bool` — default `true`.
- `secrets` module: `get(id) -> Result<Option<String>>` (`None` = no entry),
  `set(id, &str)`, `delete(id)` (missing entry is fine). Blocking; called from
  the worker on a blocking thread.
- Connecting: password in memory → use it. Else `save_password` → the worker
  reads the keychain; no entry = empty password; keychain error → the app asks
  for the password. `save_password` off → the app asks right away.
- Password prompt: small modal with the connection name, the reason, a secure
  input, Connect / Cancel. The password stays in memory for the session.
- Connection dialog: for an existing connection the password field starts
  empty with the hint "Saved in keychain — leave empty to keep"; typing
  replaces it. Unticking "Save password" removes it from the keychain. Test
  connection uses the keychain password when the field was left untouched.
- Saving the dialog: config saved immediately; the keychain write runs in the
  worker; a failure gives a warning toast and keeps the password for the
  session.

## Non-goals

- A master password or own encrypted vault.
- Encrypting other connection fields (host and user are not secrets).
