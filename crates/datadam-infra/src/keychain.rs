//! Connection passwords in the operating system's credential store:
//! Credential Manager on Windows and the Secret Service (GNOME Keyring,
//! KWallet, KeePassXC) on Linux. It also works with the Keychain on macOS,
//! where Datadam used it until version 0.3.0; now that is
//! [`crate::password_store`].
//!
//! All calls block (and on macOS may show an access prompt), so they run on a
//! worker thread, never on the UI thread.

use keyring::{Entry, Error};

use datadam_core::domain::ConnId;
use datadam_core::error::SecretError;
use datadam_core::ports::SecretStore;

pub(crate) const SERVICE: &str = "dev.datadam.datadam";

/// The name of the item with the password of one connection.
pub(crate) fn account(id: ConnId) -> String {
    format!("connection-{id}")
}

fn entry(id: ConnId) -> Result<Entry, SecretError> {
    Entry::new(SERVICE, &account(id)).map_err(describe)
}

/// Converts a keychain error at the port.
fn describe(e: Error) -> SecretError {
    match e {
        Error::NoDefaultStore | Error::NoStorageAccess(_) | Error::PlatformFailure(_) => {
            SecretError::Unavailable(e.to_string())
        }
        other => SecretError::Other(other.to_string()),
    }
}

/// The OS keychain as a [`SecretStore`].
pub struct KeyringStore;

impl KeyringStore {
    pub fn system() -> Self {
        Self
    }
}

impl SecretStore for KeyringStore {
    fn get(&self, id: ConnId) -> Result<Option<String>, SecretError> {
        match entry(id)?.get_password() {
            Ok(p) => Ok(Some(p)),
            Err(Error::NoEntry) => Ok(None),
            Err(e) => Err(describe(e)),
        }
    }

    fn set(&self, id: ConnId, password: &str) -> Result<(), SecretError> {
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

    fn delete(&self, id: ConnId) -> Result<(), SecretError> {
        match entry(id)?.delete_credential() {
            Ok(()) | Err(Error::NoEntry) => Ok(()),
            Err(e) => Err(describe(e)),
        }
    }
}
