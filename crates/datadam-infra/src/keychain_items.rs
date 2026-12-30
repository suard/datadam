//! [`KeychainItems`] with the calls of macOS itself.
//!
//! macOS lets another build of Datadam see and remove an item without a
//! question, and only asks when it wants the text. The `keyring` crate removes
//! in a way that does ask, so it is not used here.

use std::ffi::{CString, c_char, c_int, c_void};
use std::os::unix::ffi::OsStrExt as _;
use std::path::PathBuf;
use std::ptr;

use security_framework::base::Error;
use security_framework::item::{ItemClass, ItemSearchOptions, Reference, SearchResult};
use security_framework::os::macos::keychain::{SecKeychain, SecPreferencesDomain};

use datadam_core::error::SecretError;

use crate::keychain::SERVICE;
use crate::password_store::KeychainItems;

/// `errSecItemNotFound`
const NOT_FOUND: i32 = -25300;

/// Datadam's items in one keychain.
pub struct MacKeychain(Option<PathBuf>);

impl MacKeychain {
    /// The user's default keychain, where the `keyring` crate also keeps its
    /// items.
    pub fn system() -> Self {
        Self(None)
    }

    /// The keychain in this file.
    pub fn at(path: PathBuf) -> Self {
        Self(Some(path))
    }

    fn open(&self) -> Result<SecKeychain, SecretError> {
        match &self.0 {
            None => SecKeychain::default_for_domain(SecPreferencesDomain::User),
            Some(path) => SecKeychain::open(path),
        }
        .map_err(describe)
    }

    /// Whether the keychain can be reached. In one that can't, macOS says that
    /// an item does not exist, just as in an empty one. Asks nothing.
    fn check(&self) -> Result<(), SecretError> {
        let mut keychain = ptr::null();
        let mut status = 0;
        let path = self
            .0
            .as_ref()
            .map(|path| CString::new(path.as_os_str().as_bytes()));
        let path = path
            .transpose()
            .map_err(|e| SecretError::Unavailable(e.to_string()))?;
        // SAFETY: the pointers are to locals and to `path`, which outlive the
        // calls. A keychain that was given is released once.
        let code = unsafe {
            let code = match &path {
                None => {
                    SecKeychainCopyDomainDefault(SecPreferencesDomain::User as c_int, &mut keychain)
                }
                Some(path) => SecKeychainOpen(path.as_ptr(), &mut keychain),
            };
            if code != 0 || keychain.is_null() {
                code
            } else {
                let code = SecKeychainGetStatus(keychain, &mut status);
                CFRelease(keychain);
                code
            }
        };
        if code != 0 || keychain.is_null() {
            return Err(describe(Error::from_code(code)));
        }
        Ok(())
    }
}

// `security-framework` does not have these.
unsafe extern "C" {
    fn SecKeychainCopyDomainDefault(domain: c_int, keychain: *mut *const c_void) -> i32;
    fn SecKeychainOpen(path: *const c_char, keychain: *mut *const c_void) -> i32;
    fn SecKeychainGetStatus(keychain: *const c_void, status: *mut u32) -> i32;
    fn CFRelease(object: *const c_void);
}

fn describe(e: Error) -> SecretError {
    SecretError::Unavailable(e.to_string())
}

/// `None` when the result is that there is no such item.
fn found<T>(result: Result<T, Error>) -> Result<Option<T>, SecretError> {
    match result {
        Err(e) if e.code() == NOT_FOUND => Ok(None),
        result => result.map(Some).map_err(describe),
    }
}

/// Looks the item up without its text.
fn find(keychain: &SecKeychain, account: &str) -> Result<Vec<SearchResult>, SecretError> {
    let result = ItemSearchOptions::new()
        .keychains(std::slice::from_ref(keychain))
        .class(ItemClass::generic_password())
        .service(SERVICE)
        .account(account)
        .load_refs(true)
        .search();
    Ok(found(result)?.unwrap_or_default())
}

impl KeychainItems for MacKeychain {
    fn exists(&self, account: &str) -> Result<bool, SecretError> {
        let exists = !find(&self.open()?, account)?.is_empty();
        if !exists {
            self.check()?;
        }
        Ok(exists)
    }

    fn read(&self, account: &str) -> Result<Option<String>, SecretError> {
        let keychain = self.open()?;
        let Some((text, _)) = found(keychain.find_generic_password(SERVICE, account))? else {
            self.check()?;
            return Ok(None);
        };
        String::from_utf8(text.to_vec())
            .map(Some)
            .map_err(|_| SecretError::Other("The keychain item is not text".into()))
    }

    fn write(&self, account: &str, text: &str) -> Result<(), SecretError> {
        // Changing an item of another build would ask.
        self.remove(account)?;
        self.open()?
            .add_generic_password(SERVICE, account, text.as_bytes())
            .map_err(describe)
    }

    fn remove(&self, account: &str) -> Result<(), SecretError> {
        let keychain = self.open()?;
        for item in find(&keychain, account)? {
            if let SearchResult::Ref(Reference::KeychainItem(item)) = item {
                item.delete();
            }
        }
        // `delete` does not tell whether it worked.
        if self.exists(account)? {
            return Err(SecretError::Other(
                "The keychain item could not be removed".into(),
            ));
        }
        Ok(())
    }
}
