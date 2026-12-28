//! The private key that signs releases: Ed25519 in PKCS#8, one line of base64.
//! No message here holds any part of it.

use std::fs::OpenOptions;
use std::io::{ErrorKind, Write as _};
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, anyhow};
use base64::Engine as _;
use base64::prelude::BASE64_STANDARD;
use ring::rand::SystemRandom;
use ring::signature::{Ed25519KeyPair, KeyPair as _};

/// The environment variable that holds the key when signing.
pub const ENV: &str = "DATADAM_UPDATE_KEY";

const FILE: &str = "datadam-update.key";

/// Makes a key in `dir` and gives its file and the public key in base64.
pub fn generate(dir: &Path) -> Result<(PathBuf, String)> {
    let failed = || anyhow!("Making a key failed");
    let pkcs8 = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).map_err(|_| failed())?;
    let key = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).map_err(|_| failed())?;

    std::fs::create_dir_all(dir).with_context(|| format!("Creating {} failed", dir.display()))?;
    let path = dir.join(FILE);
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let mut file = options.open(&path).map_err(|e| match e.kind() {
        ErrorKind::AlreadyExists => anyhow!(
            "{} already exists. Without that key installed apps cannot update, \
             so it is not overwritten",
            path.display()
        ),
        _ => anyhow!("Creating {} failed: {e}", path.display()),
    })?;
    writeln!(file, "{}", BASE64_STANDARD.encode(pkcs8.as_ref()))
        .with_context(|| format!("Writing {} failed", path.display()))?;
    Ok((path, BASE64_STANDARD.encode(key.public_key().as_ref())))
}

/// Reads the text of a key file.
pub fn parse(text: &str) -> Result<Ed25519KeyPair> {
    // The causes are left out: they could repeat a part of the key.
    let pkcs8 = BASE64_STANDARD
        .decode(text.trim())
        .map_err(|_| anyhow!("{ENV} is not base64"))?;
    Ed25519KeyPair::from_pkcs8(&pkcs8)
        .map_err(|_| anyhow!("{ENV} is not a key made by `datadam-release keygen`"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TempDir;

    #[test]
    fn a_new_key_reads_back_and_matches_its_public_key() {
        let dir = TempDir::new();
        let (path, public) = generate(dir.path()).unwrap();
        assert_eq!(path, dir.path().join("datadam-update.key"));
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text.lines().count(), 1);
        let key = parse(&text).unwrap();
        assert_eq!(
            BASE64_STANDARD.decode(public).unwrap(),
            key.public_key().as_ref()
        );
    }

    #[cfg(unix)]
    #[test]
    fn only_the_user_can_read_a_new_key() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TempDir::new();
        let (path, _) = generate(dir.path()).unwrap();
        let mode = std::fs::metadata(path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[test]
    fn an_existing_key_is_never_overwritten() {
        let dir = TempDir::new();
        let (path, _) = generate(dir.path()).unwrap();
        let before = std::fs::read(&path).unwrap();
        let error = generate(dir.path()).unwrap_err().to_string();
        assert!(error.contains("already exists"), "{error}");
        assert_eq!(std::fs::read(&path).unwrap(), before);
    }

    #[test]
    fn a_text_that_is_not_a_key_fails_without_repeating_it() {
        for text in ["", "not base64!", "c2VjcmV0"] {
            let error = format!("{:?}", parse(text).unwrap_err());
            assert!(error.contains("DATADAM_UPDATE_KEY"), "{error}");
            assert!(text.is_empty() || !error.contains(text), "{error}");
        }
    }
}
