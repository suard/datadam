//! The signed file that describes a release, and what this build trusts: the
//! public keys, the platform and the address of the releases.
//!
//! ```text
//! datadam-update-v1 <base64 of the Ed25519 signature>
//! <payload: the release as JSON>
//! ```
//!
//! The signature covers the prefix, a newline and the payload.

use base64::Engine as _;
use base64::prelude::BASE64_STANDARD;
use datadam_core::error::UpdateError;
use ring::signature::{ED25519, Ed25519KeyPair, UnparsedPublicKey};

/// The format, and part of what is signed. A breaking change gets a new one.
const PREFIX: &str = "datadam-update-v1";

/// The largest file [`open`] looks at.
pub const MAX_LEN: usize = 64 * 1024;

const PUBLIC_KEY_LEN: usize = 32;

/// Signs `payload` and gives the text of the file.
pub fn seal(payload: &str, key: &Ed25519KeyPair) -> String {
    let signature = BASE64_STANDARD.encode(key.sign(&signed_bytes(payload)));
    format!("{PREFIX} {signature}\n{payload}")
}

/// The payload of `text`, once one of `keys` has verified it. Nothing in the
/// payload is looked at before that.
pub fn open<'a>(text: &'a str, keys: &[Vec<u8>]) -> Result<&'a str, UpdateError> {
    let untrusted = |what: &str| UpdateError::Untrusted(what.into());
    if text.len() > MAX_LEN {
        return Err(untrusted("The update file is too large"));
    }
    let (header, payload) = text
        .split_once('\n')
        .ok_or_else(|| untrusted("The update file has no payload"))?;
    let signature = header
        .strip_prefix(PREFIX)
        .and_then(|rest| rest.strip_prefix(' '))
        .ok_or_else(|| untrusted("The update file has an unknown format"))?;
    let signature = BASE64_STANDARD
        .decode(signature)
        .map_err(|_| untrusted("The signature of the update file is not base64"))?;
    let signed = signed_bytes(payload);
    let verified = keys.iter().any(|key| {
        UnparsedPublicKey::new(&ED25519, key)
            .verify(&signed, &signature)
            .is_ok()
    });
    if verified {
        Ok(payload)
    } else {
        Err(untrusted("The signature of the update file is wrong"))
    }
}

fn signed_bytes(payload: &str) -> Vec<u8> {
    format!("{PREFIX}\n{payload}").into_bytes()
}

/// The keys this build accepts releases from; none means it cannot update.
/// `DATADAM_UPDATE_PUBLIC_KEY`, set while compiling, replaces them in tests; the
/// program then holds [`TEST_BUILD_MARK`].
pub fn public_keys() -> Vec<Vec<u8>> {
    // Unused otherwise, so the compiler would leave it out.
    std::hint::black_box(TEST_BUILD);
    parse_keys(KEY_OVERRIDE.unwrap_or(include_str!("../update-key.pub")))
}

/// One base64 key per line; `#` starts a comment line. A line that is not a
/// key is skipped: that can only lead to trusting less.
fn parse_keys(text: &str) -> Vec<Vec<u8>> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.starts_with('#'))
        .filter_map(|line| BASE64_STANDARD.decode(line).ok())
        .filter(|key| key.len() == PUBLIC_KEY_LEN)
        .collect()
}

/// Lowercase hex, as a release describes its hash.
pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The name of this system in a release, or `None` when there are no releases
/// for it.
pub fn platform() -> Option<&'static str> {
    cfg!(all(target_os = "macos", target_arch = "aarch64")).then_some("macos-arm64")
}

/// Where releases are published.
const RELEASES_URL: &str = "https://github.com/suard/nos-data-dam/releases";

const KEY_OVERRIDE: Option<&str> = option_env!("DATADAM_UPDATE_PUBLIC_KEY");

const URL_OVERRIDE: Option<&str> = option_env!("DATADAM_UPDATE_URL");

/// Is in every program that looks for releases at another address or accepts
/// another key, so that the release tool can refuse it.
pub const TEST_BUILD_MARK: &str = "datadam test build: update address or key replaced";

const TEST_BUILD: &str = if is_test_tool() { TEST_BUILD_MARK } else { "" };

/// Whether this program itself was compiled with another address or key.
pub const fn is_test_tool() -> bool {
    URL_OVERRIDE.is_some() || KEY_OVERRIDE.is_some()
}

/// Whether the bytes of a program hold [`TEST_BUILD_MARK`].
pub fn is_test_build(program: &[u8]) -> bool {
    // Written backwards, so that a program that calls this does not hold the
    // mark itself. Two halves are not enough: they can end up side by side.
    let mut mark = *b"decalper yek ro sserdda etadpu :dliub tset madatad";
    mark.reverse();
    let first = mark[0];
    program
        .iter()
        .enumerate()
        .any(|(i, byte)| *byte == first && program[i..].starts_with(&mark))
}

/// The address releases are looked for under. `DATADAM_UPDATE_URL`, set while
/// compiling, replaces it in tests; the program then holds [`TEST_BUILD_MARK`].
pub fn base_url() -> &'static str {
    // Unused otherwise, so the compiler would leave it out.
    std::hint::black_box(TEST_BUILD);
    URL_OVERRIDE.unwrap_or(RELEASES_URL)
}

#[cfg(test)]
mod tests {
    use ring::rand::SystemRandom;
    use ring::signature::KeyPair as _;

    use super::*;

    const PAYLOAD: &str = "{\"notes\":\"Één\\nregel\"}\nsecond line\n";

    /// A key that exists only during the test.
    fn throwaway() -> (Ed25519KeyPair, Vec<u8>) {
        let pkcs8 = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).unwrap();
        let key = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap();
        let public = key.public_key().as_ref().to_vec();
        (key, public)
    }

    fn refused(text: &str, keys: &[Vec<u8>]) -> bool {
        matches!(open(text, keys), Err(UpdateError::Untrusted(_)))
    }

    #[test]
    fn a_sealed_payload_opens_unchanged() {
        let (key, public) = throwaway();
        let text = seal(PAYLOAD, &key);
        assert!(text.starts_with("datadam-update-v1 "));
        assert_eq!(open(&text, &[public]), Ok(PAYLOAD));
    }

    #[test]
    fn the_signature_covers_the_prefix_and_the_payload() {
        // The format of spec 3.2, checked without `open`.
        let (key, public) = throwaway();
        let text = seal(PAYLOAD, &key);
        let (header, _) = text.split_once('\n').unwrap();
        let signature = BASE64_STANDARD
            .decode(header.strip_prefix("datadam-update-v1 ").unwrap())
            .unwrap();
        let signed = format!("datadam-update-v1\n{PAYLOAD}");
        ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, public)
            .verify(signed.as_bytes(), &signature)
            .unwrap();
    }

    #[test]
    fn any_changed_byte_is_refused() {
        let (key, public) = throwaway();
        let keys = [public];
        let text = seal(PAYLOAD, &key);
        for i in 0..text.len() {
            let mut bytes = text.clone().into_bytes();
            // Stays ASCII where it was; elsewhere it is no longer UTF-8.
            bytes[i] ^= 1;
            if let Ok(changed) = String::from_utf8(bytes) {
                assert!(refused(&changed, &keys), "byte {i}: {changed}");
            }
        }
    }

    #[test]
    fn added_or_missing_text_is_refused() {
        let (key, public) = throwaway();
        let keys = [public];
        let text = seal(PAYLOAD, &key);
        for changed in [
            String::new(),
            "datadam-update-v1".into(),
            "datadam-update-v1 \n".into(),
            format!("{text} "),
            format!("\n{text}"),
            text[..text.len() - 1].to_string(),
            text.replacen('\n', "\r\n", 1),
            text.replacen("-v1 ", "-v2 ", 1),
        ] {
            assert!(refused(&changed, &keys), "{changed:?}");
        }
    }

    #[test]
    fn only_a_listed_key_is_accepted() {
        let (key, public) = throwaway();
        let (_, other) = throwaway();
        let text = seal(PAYLOAD, &key);
        assert!(refused(&text, &[]));
        assert!(refused(&text, std::slice::from_ref(&other)));
        assert_eq!(open(&text, &[other, public]), Ok(PAYLOAD));
    }

    #[test]
    fn more_than_64_kib_is_refused_even_when_signed() {
        let (key, public) = throwaway();
        let keys = [public];
        let header = seal("", &key).len();
        let fits = seal(&"a".repeat(64 * 1024 - header), &key);
        assert_eq!(fits.len(), 64 * 1024);
        assert!(open(&fits, &keys).is_ok());
        assert!(refused(
            &seal(&"a".repeat(64 * 1024 - header + 1), &key),
            &keys
        ));
    }

    #[test]
    fn a_key_file_has_comments_and_one_key_per_line() {
        let one = BASE64_STANDARD.encode([1; 32]);
        let two = BASE64_STANDARD.encode([2; 32]);
        let text = format!("# old\n{one}\n\n  # new\n {two} \r\nnonsense\nAAAA\n");
        assert_eq!(parse_keys(&text), [vec![1; 32], vec![2; 32]]);
        assert!(parse_keys("# only a comment\n").is_empty());
    }

    #[test]
    fn every_committed_key_is_a_key() {
        let committed = include_str!("../update-key.pub");
        let lines = committed.lines().map(str::trim);
        let keys = lines.filter(|l| !l.is_empty() && !l.starts_with('#'));
        assert_eq!(parse_keys(committed).len(), keys.count());
    }

    #[test]
    fn a_program_with_another_address_or_key_is_recognized() {
        let program = |text: &str| [b"\xcf\xfa ", text.as_bytes(), b"\0"].concat();
        assert!(is_test_build(&program(TEST_BUILD_MARK)));
        assert!(!is_test_build(&program(&TEST_BUILD_MARK[1..])));
        assert!(!is_test_build(&program(
            &TEST_BUILD_MARK[..TEST_BUILD_MARK.len() - 1]
        )));
    }
}
