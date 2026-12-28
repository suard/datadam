//! Signs the description of a release.

use std::path::Path;

use anyhow::{Context as _, Result, bail, ensure};
use datadam_core::domain::update::{Release, Version};
use datadam_infra::envelope;
use ring::digest::{SHA256, digest};
use ring::signature::{Ed25519KeyPair, KeyPair as _};

use crate::{PLATFORM, zip_name};

/// Describes and signs the zip of `version` in `dist`: writes the `.update`
/// file and `notes.md` there. `trusted` are the public keys Datadam accepts.
pub fn sign(
    dist: &Path,
    version: Version,
    notes: &str,
    key: &Ed25519KeyPair,
    trusted: &[Vec<u8>],
) -> Result<()> {
    if !trusted.iter().any(|t| t == key.public_key().as_ref()) {
        bail!(
            "The public half of this private key is not in \
             crates/datadam-infra/update-key.pub, so no Datadam would accept the release"
        );
    }
    let file = zip_name(version);
    let path = dist.join(&file);
    let zip = std::fs::read(&path).with_context(|| format!("Reading {} failed", path.display()))?;
    let release = Release {
        version,
        platform: PLATFORM.into(),
        file,
        size: zip.len() as u64,
        sha256: hex(digest(&SHA256, &zip).as_ref()),
        notes: notes.into(),
    };
    release.check().map_err(detail)?;

    let text = envelope::seal(&serde_json::to_string(&release)?, key);
    // Read back as Datadam will when it checks for updates. The zip itself is
    // not looked into: `bundle` verified it.
    let payload = envelope::open(&text, trusted).map_err(detail)?;
    let read: Release = serde_json::from_str(payload)?;
    ensure!(
        read == release,
        "The signed file does not read back the same"
    );

    let write = |name: &str, text: &str| {
        let path = dist.join(name);
        std::fs::write(&path, text).with_context(|| format!("Writing {} failed", path.display()))
    };
    write(&format!("datadam-{PLATFORM}.update"), &text)?;
    write("notes.md", &format!("{notes}\n"))
}

/// `UpdateError` hides the details, which are for the log; here they matter.
fn detail(error: datadam_core::error::UpdateError) -> anyhow::Error {
    anyhow::anyhow!("{error:?}")
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TempDir;

    const VERSION: Version = Version {
        major: 0,
        minor: 2,
        patch: 0,
    };

    fn throwaway() -> (Ed25519KeyPair, Vec<u8>) {
        let pkcs8 = Ed25519KeyPair::generate_pkcs8(&ring::rand::SystemRandom::new()).unwrap();
        let key = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap();
        let public = key.public_key().as_ref().to_vec();
        (key, public)
    }

    fn dist() -> TempDir {
        let dir = TempDir::new();
        std::fs::write(dir.path().join("Datadam-0.2.0-macos-arm64.zip"), "abc").unwrap();
        dir
    }

    #[test]
    fn the_signed_file_describes_the_zip() {
        let (key, public) = throwaway();
        let dist = dist();
        let notes = "- \"Faster\"\n- Één";
        sign(
            dist.path(),
            VERSION,
            notes,
            &key,
            std::slice::from_ref(&public),
        )
        .unwrap();

        let text = std::fs::read_to_string(dist.path().join("datadam-macos-arm64.update")).unwrap();
        assert_eq!(text.lines().count(), 2);
        let payload = envelope::open(&text, &[public]).unwrap();
        let release: Release = serde_json::from_str(payload).unwrap();
        assert_eq!(
            release,
            Release {
                version: VERSION,
                platform: "macos-arm64".into(),
                file: "Datadam-0.2.0-macos-arm64.zip".into(),
                size: 3,
                // The SHA-256 test vector for "abc".
                sha256: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad".into(),
                notes: notes.into(),
            }
        );
        let written = std::fs::read_to_string(dist.path().join("notes.md")).unwrap();
        assert_eq!(written, format!("{notes}\n"));
    }

    #[test]
    fn a_key_that_datadam_does_not_know_is_refused() {
        let (key, _) = throwaway();
        let (_, other) = throwaway();
        for trusted in [vec![], vec![other]] {
            let dist = dist();
            let error = sign(dist.path(), VERSION, "- New", &key, &trusted).unwrap_err();
            assert!(error.to_string().contains("update-key.pub"), "{error}");
            assert_eq!(std::fs::read_dir(dist.path()).unwrap().count(), 1);
        }
    }

    #[test]
    fn a_missing_or_empty_zip_fails() {
        let (key, public) = throwaway();
        let trusted = [public];
        let dir = TempDir::new();
        let error = sign(dir.path(), VERSION, "- New", &key, &trusted).unwrap_err();
        assert!(
            error.to_string().contains("Datadam-0.2.0-macos-arm64.zip"),
            "{error}"
        );
        std::fs::write(dir.path().join("Datadam-0.2.0-macos-arm64.zip"), "").unwrap();
        assert!(sign(dir.path(), VERSION, "- New", &key, &trusted).is_err());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }
}
