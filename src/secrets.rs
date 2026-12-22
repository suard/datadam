//! Connection passwords in the operating system's credential store: the
//! Keychain on macOS, Credential Manager on Windows and the Secret Service
//! (GNOME Keyring, KWallet, KeePassXC) on Linux.
//!
//! All calls block (and on macOS may show an access prompt), so they run on a
//! worker thread, never on the UI thread.

use keyring::{Entry, Error};

use crate::config::ConnId;

const SERVICE: &str = "dev.datadam.datadam";

fn entry(id: ConnId) -> Result<Entry, String> {
    Entry::new(SERVICE, &format!("connection-{id}")).map_err(describe)
}

/// A short, user-facing explanation of a keychain error.
fn describe(e: Error) -> String {
    match e {
        Error::NoDefaultStore | Error::NoStorageAccess(_) | Error::PlatformFailure(_) => {
            format!("No keychain available ({e})")
        }
        other => format!("Keychain error: {other}"),
    }
}

/// The saved password, or `None` when there is none.
pub fn get(id: ConnId) -> Result<Option<String>, String> {
    match entry(id)?.get_password() {
        Ok(p) => Ok(Some(p)),
        Err(Error::NoEntry) => Ok(None),
        Err(e) => Err(describe(e)),
    }
}

pub fn set(id: ConnId, password: &str) -> Result<(), String> {
    let entry = entry(id)?;
    // On macOS, changing an existing item first reads its password and then
    // modifies it: two prompts when another build of datadam saved it (every
    // build has a new ad-hoc signature). Removing it asks only once, and the
    // new item trusts this build, so connecting later asks nothing.
    #[cfg(target_os = "macos")]
    match entry.delete_credential() {
        Ok(()) | Err(Error::NoEntry) => {}
        Err(e) => return Err(describe(e)),
    }
    entry.set_password(password).map_err(describe)
}

/// Removes the saved password; a missing entry is fine.
pub fn delete(id: ConnId) -> Result<(), String> {
    match entry(id)?.delete_credential() {
        Ok(()) | Err(Error::NoEntry) => Ok(()),
        Err(e) => Err(describe(e)),
    }
}
