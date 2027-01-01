//! [`KeychainItems`] with the calls of macOS itself.
//!
//! macOS lets another build of Datadam see and remove an item without a
//! question, and only asks when it wants the text. The `keyring` crate removes
//! in a way that does ask, so it is not used here.

use std::ffi::{CString, c_char, c_int, c_void};
use std::os::unix::ffi::OsStrExt as _;
use std::path::PathBuf;
use std::ptr;
use std::sync::Arc;
use std::time::Duration;

use security_framework::base::Error;
use security_framework::os::macos::keychain::{SecKeychain, SecPreferencesDomain};

use datadam_core::error::SecretError;

use crate::keychain::SERVICE;
use crate::password_store::{KeychainItem, KeychainItems};

/// `errSecItemNotFound`
const NOT_FOUND: i32 = -25300;
/// `errSecInvalidRecord`: the item was removed, and maybe made again.
const INVALID_RECORD: i32 = -67701;
/// `kSecModDateItemAttr`
const MODIFIED: u32 = u32::from_be_bytes(*b"mdat");

// What `security-framework` does not have, or without the result.
//
// SAFETY: as in `SecKeychain.h`, `SecKeychainItem.h` and `CFBase.h`. `OSStatus`
// is an `i32`, `UInt32` and `SecItemClass` are a `u32`, and every `…Ref` is a
// pointer. macOS only reads `info`, which is not `const` there.
unsafe extern "C" {
    fn SecKeychainCopyDomainDefault(domain: c_int, keychain: *mut *const c_void) -> i32;
    fn SecKeychainOpen(path: *const c_char, keychain: *mut *const c_void) -> i32;
    fn SecKeychainGetStatus(keychain: *const c_void, status: *mut u32) -> i32;
    fn SecKeychainFindGenericPassword(
        keychain: *const c_void,
        service_len: u32,
        service: *const c_char,
        account_len: u32,
        account: *const c_char,
        text_len: *mut u32,
        text: *mut *mut c_void,
        item: *mut *const c_void,
    ) -> i32;
    fn SecKeychainItemCopyAttributesAndData(
        item: *const c_void,
        info: *const AttributeInfo,
        class: *mut u32,
        attributes: *mut *mut c_void,
        text_len: *mut u32,
        text: *mut *mut c_void,
    ) -> i32;
    fn SecKeychainItemFreeAttributesAndData(attributes: *mut c_void, text: *mut c_void) -> i32;
    fn SecKeychainItemDelete(item: *const c_void) -> i32;
    fn CFRelease(object: *const c_void);
}

/// `SecKeychainAttributeInfo`: which attributes to give. `tag` and `format` point
/// to `count` numbers each.
#[repr(C)]
struct AttributeInfo {
    count: u32,
    tag: *const u32,
    format: *const u32,
}

/// An object of macOS that is ours to release.
struct Object(*const c_void);

// SAFETY: nothing in a keychain or an item belongs to one thread, and the last
// `CFRelease` may come from any.
unsafe impl Send for Object {}
// SAFETY: macOS takes a lock of the item or the keychain in each call. Its
// documentation does not promise that, but its source does so, and
// `security-framework` also counts on it.
unsafe impl Sync for Object {}

impl Drop for Object {
    fn drop(&mut self) {
        // SAFETY: `made` only takes objects that are not null and ours: each call
        // that gives one has retained it for us. This is the only release.
        unsafe { CFRelease(self.0) };
    }
}

/// The object that a call gave, or its error.
fn made(code: i32, object: *const c_void) -> Result<Object, Error> {
    if code != 0 || object.is_null() {
        return Err(Error::from_code(code));
    }
    Ok(Object(object))
}

fn describe(e: Error) -> SecretError {
    SecretError::Unavailable(e.to_string())
}

/// `false` when the item is not there anymore, or was changed since.
fn still_there(code: i32) -> Result<bool, SecretError> {
    match code {
        0 => Ok(true),
        NOT_FOUND | INVALID_RECORD => Ok(false),
        code => Err(describe(Error::from_code(code))),
    }
}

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

    fn open(&self) -> Result<Object, SecretError> {
        let mut keychain = ptr::null();
        let path = self.0.as_ref();
        let path = path.map(|path| CString::new(path.as_os_str().as_bytes()));
        let path = path
            .transpose()
            .map_err(|e| SecretError::Unavailable(e.to_string()))?;
        // SAFETY: the pointers are to a local and to `path`, which outlive the
        // calls.
        let code = unsafe {
            match &path {
                None => {
                    SecKeychainCopyDomainDefault(SecPreferencesDomain::User as c_int, &mut keychain)
                }
                Some(path) => SecKeychainOpen(path.as_ptr(), &mut keychain),
            }
        };
        made(code, keychain).map_err(describe)
    }
}

/// An item. macOS ties this to the item itself, not to its name: once another
/// program removes it and makes it again, even within the same second, the calls
/// fail and leave the new one alone.
struct MacItem(Object);

impl KeychainItem for MacItem {
    fn read(&self) -> Result<String, SecretError> {
        let (mut len, mut text) = (0, ptr::null_mut());
        // SAFETY: the item lives as long as `self`, and the pointers are to
        // locals, or null for what we do not ask. On success `text` is null or
        // points to `len` bytes, which are copied before they are freed, once.
        let bytes = unsafe {
            let code = SecKeychainItemCopyAttributesAndData(
                self.0.0,
                ptr::null(),
                ptr::null_mut(),
                ptr::null_mut(),
                &mut len,
                &mut text,
            );
            if code != 0 {
                return Err(describe(Error::from_code(code)));
            }
            if text.is_null() {
                Vec::new()
            } else {
                let bytes = std::slice::from_raw_parts(text.cast::<u8>(), len as usize).to_vec();
                SecKeychainItemFreeAttributesAndData(ptr::null_mut(), text);
                bytes
            }
        };
        String::from_utf8(bytes)
            .map_err(|_| SecretError::Other("The keychain item is not text".into()))
    }

    fn is_current(&self) -> Result<bool, SecretError> {
        let (tag, format) = (MODIFIED, 0);
        let info = AttributeInfo {
            count: 1,
            tag: &tag,
            format: &format,
        };
        let mut attributes = ptr::null_mut();
        // SAFETY: the item lives as long as `self`, and the pointers are to
        // locals, or null for what we do not ask. `info` has one tag and one
        // format, as its count says. Attributes that were given are freed once.
        let code = unsafe {
            let code = SecKeychainItemCopyAttributesAndData(
                self.0.0,
                &info,
                ptr::null_mut(),
                &mut attributes,
                ptr::null_mut(),
                ptr::null_mut(),
            );
            if code == 0 && !attributes.is_null() {
                SecKeychainItemFreeAttributesAndData(attributes, ptr::null_mut());
            }
            code
        };
        still_there(code)
    }

    fn remove(&self) -> Result<(), SecretError> {
        // SAFETY: the item lives as long as `self`.
        still_there(unsafe { SecKeychainItemDelete(self.0.0) }).map(|_| ())
    }
}

impl KeychainItems for MacKeychain {
    fn find(&self, account: &str) -> Result<Option<Arc<dyn KeychainItem>>, SecretError> {
        let keychain = self.open()?;
        // While another thread has the item from before a change, macOS gives
        // that one again. Mostly that thread is done in a moment.
        for _ in 0..10 {
            let mut item = ptr::null();
            // SAFETY: the keychain and the texts outlive the call, the texts go
            // with their lengths and need no NUL, and `item` is a local.
            // Without a place for the text, macOS does not read it.
            let code = unsafe {
                SecKeychainFindGenericPassword(
                    keychain.0,
                    SERVICE.len() as u32,
                    SERVICE.as_ptr().cast(),
                    account.len() as u32,
                    account.as_ptr().cast(),
                    ptr::null_mut(),
                    ptr::null_mut(),
                    &mut item,
                )
            };
            if code == NOT_FOUND {
                // A keychain that can't be reached looks like an empty one.
                let mut status = 0;
                // SAFETY: `keychain` lives on, and `status` is a local.
                let code = unsafe { SecKeychainGetStatus(keychain.0, &mut status) };
                return match code {
                    0 => Ok(None),
                    code => Err(describe(Error::from_code(code))),
                };
            }
            let item = MacItem(made(code, item).map_err(describe)?);
            if item.is_current()? {
                return Ok(Some(Arc::new(item)));
            }
            drop(item);
            std::thread::sleep(Duration::from_millis(20));
        }
        Err(SecretError::Other(
            "The keychain item was just changed; try again".into(),
        ))
    }

    fn write(&self, account: &str, text: &str) -> Result<(), SecretError> {
        // Changing an item of another build would ask.
        self.remove(account)?;
        match &self.0 {
            None => SecKeychain::default_for_domain(SecPreferencesDomain::User),
            Some(path) => SecKeychain::open(path),
        }
        .and_then(|keychain| keychain.add_generic_password(SERVICE, account, text.as_bytes()))
        .map_err(describe)
    }

    fn remove(&self, account: &str) -> Result<(), SecretError> {
        if let Some(item) = self.find(account)? {
            item.remove()?;
        }
        if self.exists(account)? {
            return Err(SecretError::Other(
                "The keychain item could not be removed".into(),
            ));
        }
        Ok(())
    }
}
