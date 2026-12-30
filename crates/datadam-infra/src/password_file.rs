//! `passwords.json`: the saved passwords, each encrypted by itself with one
//! key that is not in the file. The file says which key that is.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::ErrorKind;
use std::path::Path;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use ring::aead::{AES_256_GCM, Aad, LessSafeKey, NONCE_LEN, Nonce, UnboundKey};
use ring::rand::{SecureRandom as _, SystemRandom};
use serde::{Deserialize, Serialize};

use datadam_core::domain::ConnId;
use datadam_core::error::SecretError;

use crate::{envelope, private_file};

const VERSION: u64 = 1;
const KEY_LEN: usize = 32;

/// The key of one file. It has no `Debug`, so that it is in no log.
pub(crate) struct Key {
    pub id: String,
    /// As it is kept in the keychain: `1:<key id>:<base64 of the key>`.
    pub text: String,
    key: LessSafeKey,
}

impl Key {
    pub fn random() -> Result<Self, SecretError> {
        let id = envelope::hex(&random::<8>()?);
        let key = BASE64.encode(random::<KEY_LEN>()?);
        Self::parse(&format!("1:{id}:{key}"))
            .ok_or_else(|| SecretError::Other("Making a key failed".into()))
    }

    /// `None` when the text is not a key.
    pub fn parse(text: &str) -> Option<Self> {
        let (id, key) = text.strip_prefix("1:")?.split_once(':')?;
        let hex = |b: u8| matches!(b, b'0'..=b'9' | b'a'..=b'f');
        if id.len() != 16 || !id.bytes().all(hex) {
            return None;
        }
        let key = UnboundKey::new(&AES_256_GCM, &BASE64.decode(key).ok()?).ok()?;
        Some(Self {
            id: id.into(),
            text: text.into(),
            key: LessSafeKey::new(key),
        })
    }

    pub fn seal(&self, id: ConnId, password: &str) -> Result<Entry, SecretError> {
        let nonce = random::<NONCE_LEN>()?;
        let mut data = password.as_bytes().to_vec();
        self.key
            .seal_in_place_append_tag(
                Nonce::assume_unique_for_key(nonce),
                Aad::from(belongs_to(id)),
                &mut data,
            )
            .map_err(|_| SecretError::Other("Encrypting the password failed".into()))?;
        Ok(Entry {
            nonce: BASE64.encode(nonce),
            data: BASE64.encode(data),
        })
    }

    /// `None` when the entry is damaged, or made for another connection or
    /// with another key.
    pub fn open(&self, id: ConnId, entry: &Entry) -> Option<String> {
        let nonce = BASE64.decode(&entry.nonce).ok()?;
        let nonce = Nonce::try_assume_unique_for_key(&nonce).ok()?;
        let mut data = BASE64.decode(&entry.data).ok()?;
        let opened = self
            .key
            .open_in_place(nonce, Aad::from(belongs_to(id)), &mut data);
        String::from_utf8(opened.ok()?.to_vec()).ok()
    }
}

/// Ties an entry to its connection: it does not open for another one.
fn belongs_to(id: ConnId) -> String {
    format!("datadam-password-v1:{id}")
}

fn random<const N: usize>() -> Result<[u8; N], SecretError> {
    let mut bytes = [0; N];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| SecretError::Other("The system gave no random numbers".into()))?;
    Ok(bytes)
}

/// An encrypted password, as base64.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Entry {
    nonce: String,
    data: String,
}

/// The file. All its passwords are encrypted with the key `key_id`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct PasswordFile {
    version: u64,
    pub key_id: String,
    /// An earlier file was lost, so a missing entry may be a lost password.
    pub incomplete: bool,
    /// `None` when it was removed, so that it does not count as lost. An
    /// account without a password has an entry, with an empty text.
    pub passwords: BTreeMap<ConnId, Option<Entry>>,
}

/// What is at the place of the file.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Contents {
    Missing,
    Damaged,
    /// A newer Datadam wrote it. This version leaves it alone.
    Newer,
    Usable(PasswordFile),
}

impl PasswordFile {
    pub fn new(key_id: &str, incomplete: bool) -> Self {
        Self {
            version: VERSION,
            key_id: key_id.into(),
            incomplete,
            passwords: BTreeMap::new(),
        }
    }

    pub fn write(&self, path: &Path) -> Result<(), SecretError> {
        let text = serde_json::to_string_pretty(self);
        let text = text.map_err(|e| SecretError::Other(e.to_string()))?;
        private_file::write(path, &text).map_err(|e| SecretError::Other(format!("{e:#}")))
    }
}

/// An error only when the file is there and can not be read at all: it may be
/// fine, so it is not called damaged.
pub(crate) fn read(path: &Path) -> Result<Contents, SecretError> {
    #[derive(Deserialize)]
    struct Version {
        version: u64,
    }
    let bytes = match std::fs::read(path) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Contents::Missing),
        bytes => bytes.map_err(|e| failed("Reading", path, &e))?,
    };
    Ok(match serde_json::from_slice::<Version>(&bytes) {
        Ok(v) if v.version > VERSION => Contents::Newer,
        Ok(v) if v.version == VERSION => {
            serde_json::from_slice(&bytes).map_or(Contents::Damaged, Contents::Usable)
        }
        _ => Contents::Damaged,
    })
}

/// Waits until no other Datadam changes the file. The lock ends when the
/// result is dropped. Its file stays, so that everyone locks the same one.
pub(crate) fn lock(path: &Path) -> Result<File, SecretError> {
    let path = path.with_extension("lock");
    if let Some(dir) = path.parent() {
        private_file::create_private_dir(dir).map_err(|e| SecretError::Other(format!("{e:#}")))?;
    }
    let mut options = File::options();
    options.write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options.open(&path);
    let file = file.map_err(|e| failed("Opening", &path, &e))?;
    file.lock().map_err(|e| failed("Locking", &path, &e))?;
    Ok(file)
}

/// Keeps a file that can not be used, in place of one that was kept before.
pub(crate) fn set_aside(path: &Path) -> Result<(), SecretError> {
    let aside = path.with_file_name("passwords-unreadable.json");
    std::fs::rename(path, &aside).map_err(|e| failed("Renaming", path, &e))?;
    eprintln!(
        "Kept the unusable {} as {}",
        path.display(),
        aside.display()
    );
    Ok(())
}

fn failed(what: &str, path: &Path, e: &std::io::Error) -> SecretError {
    SecretError::Other(format!("{what} {} failed: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TempDir;

    const PASSWORD: &str = "s3cret 'with' quotes é";

    /// A file with [`PASSWORD`] for connection 7, and none for 8.
    fn example(key: &Key) -> PasswordFile {
        let mut file = PasswordFile::new(&key.id, false);
        let entry = key.seal(7, PASSWORD).unwrap();
        file.passwords.insert(7, Some(entry));
        file.passwords.insert(8, None);
        file
    }

    #[test]
    fn a_password_survives_a_round_trip() {
        let dir = TempDir::new();
        let path = dir.path().join("passwords.json");
        assert_eq!(read(&path), Ok(Contents::Missing));
        let key = Key::random().unwrap();
        let file = example(&key);
        file.write(&path).unwrap();
        let Contents::Usable(found) = read(&path).unwrap() else {
            panic!("not usable");
        };
        assert_eq!(found, file);
        assert_eq!(found.passwords[&8], None);
        let entry = found.passwords[&7].as_ref().unwrap();
        // The key as the keychain gives it back.
        let key = Key::parse(&key.text).unwrap();
        assert_eq!(key.open(7, entry).as_deref(), Some(PASSWORD));
    }

    #[test]
    fn every_write_looks_different() {
        let key = Key::random().unwrap();
        let (one, two) = (key.seal(7, PASSWORD), key.seal(7, PASSWORD));
        let (one, two) = (one.unwrap(), two.unwrap());
        assert_ne!(one.nonce, two.nonce);
        assert_ne!(one.data, two.data);
        assert_eq!(BASE64.decode(one.nonce).unwrap().len(), 12);
    }

    #[test]
    fn an_entry_only_opens_as_it_was_made() {
        let key = Key::random().unwrap();
        let entry = key.seal(7, PASSWORD).unwrap();
        assert!(key.open(8, &entry).is_none(), "another connection");
        assert!(Key::random().unwrap().open(7, &entry).is_none());
        let changed = |text: &str, at: usize| {
            let mut bytes = BASE64.decode(text).unwrap();
            bytes[at] ^= 1;
            BASE64.encode(bytes)
        };
        for at in 0..BASE64.decode(&entry.data).unwrap().len() {
            let data = changed(&entry.data, at);
            assert!(
                key.open(
                    7,
                    &Entry {
                        data,
                        ..entry.clone()
                    }
                )
                .is_none()
            );
        }
        for nonce in [changed(&entry.nonce, 0), "AAAA".into(), "?".into()] {
            assert!(
                key.open(
                    7,
                    &Entry {
                        nonce,
                        ..entry.clone()
                    }
                )
                .is_none()
            );
        }
    }

    #[test]
    fn the_file_has_the_agreed_form_and_no_password() {
        let dir = TempDir::new();
        let path = dir.path().join("passwords.json");
        let key = Key::random().unwrap();
        example(&key).write(&path).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        for secret in [PASSWORD, &BASE64.encode(PASSWORD), &key.text] {
            assert!(!text.contains(secret));
        }
        assert!(!text.contains(key.text.rsplit(':').next().unwrap()));
        let mut json: serde_json::Value = serde_json::from_str(&text).unwrap();
        for field in ["nonce", "data"] {
            assert!(json["passwords"]["7"][field].is_string());
            json["passwords"]["7"][field] = "x".into();
        }
        assert_eq!(
            json,
            serde_json::json!({
                "version": 1, "key_id": key.id, "incomplete": false,
                "passwords": { "7": { "nonce": "x", "data": "x" }, "8": null }
            })
        );
    }

    #[cfg(unix)]
    #[test]
    fn the_files_are_for_the_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TempDir::new();
        let path = dir.path().join("passwords.json");
        let lock = lock(&path).unwrap();
        example(&Key::random().unwrap()).write(&path).unwrap();
        drop(lock);
        for name in ["passwords.json", "passwords.lock"] {
            let file = std::fs::metadata(dir.path().join(name)).unwrap();
            assert_eq!(file.permissions().mode() & 0o777, 0o600, "{name}");
        }
    }

    #[test]
    fn tells_a_damaged_file_from_a_newer_one() {
        let dir = TempDir::new();
        let path = dir.path().join("passwords.json");
        let found = |content: &[u8]| {
            std::fs::write(&path, content).unwrap();
            read(&path).unwrap()
        };
        for damaged in [
            &b""[..],
            b"{ broken",
            b"\xff\xfe",
            b"{}",
            br#"{"version":0,"key_id":"a","incomplete":false,"passwords":{}}"#,
            br#"{"version":1,"key_id":"a"}"#,
            br#"{"version":1,"key_id":"a","incomplete":false,"passwords":{"x":null}}"#,
        ] {
            assert_eq!(found(damaged), Contents::Damaged, "{damaged:?}");
        }
        let newer = br#"{"version":2,"something":"else"}"#;
        assert_eq!(found(newer), Contents::Newer);
    }

    #[test]
    fn a_file_that_can_not_be_read_is_not_called_damaged() {
        let dir = TempDir::new();
        assert!(read(dir.path()).is_err(), "a folder in its place");
    }

    #[test]
    fn only_the_agreed_text_is_a_key() {
        let key = Key::random().unwrap();
        let text = &key.text;
        assert_eq!(text.split(':').count(), 3);
        assert!(text.starts_with(&format!("1:{}:", key.id)));
        assert!(Key::parse(text).is_some());
        for wrong in [
            "",
            "hunter2",
            &text.replacen('1', "2", 1),
            &text[..text.len() - 4],
            &format!("{text}AAAA"),
            &format!("1:{}", text.rsplit(':').next().unwrap()),
            &format!("1:zz:{}", text.rsplit(':').next().unwrap()),
        ] {
            assert!(Key::parse(wrong).is_none(), "{}", wrong.len());
        }
    }
}
