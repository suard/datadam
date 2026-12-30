//! Updating Datadam itself: what a version and a release are, the user's
//! choices, and why a copy may not be able to update.

use std::fmt;
use std::str::FromStr;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::error::UpdateError;

/// Where people find the releases. The updater looks under the same address.
pub const RELEASES_URL: &str = "https://github.com/suard/datadam/releases";

/// The largest download a release may ask for.
const MAX_SIZE: u64 = 200 * 1024 * 1024;

/// Exactly `major.minor.patch`: no `v`, no suffix, no leading zeros. Ordered
/// by number.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Version {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
}

/// A text that is not a [`Version`].
#[derive(Clone, Debug, Error, PartialEq, Eq)]
#[error("{0:?} is not a version like 1.2.3")]
pub struct InvalidVersion(pub String);

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

impl FromStr for Version {
    type Err = InvalidVersion;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let number = |part: &str| -> Option<u64> {
            let plain = part.bytes().all(|b| b.is_ascii_digit());
            let leading_zero = part.len() > 1 && part.starts_with('0');
            (plain && !leading_zero).then(|| part.parse().ok())?
        };
        let parts: Option<Vec<u64>> = text.split('.').map(number).collect();
        match parts.as_deref() {
            Some(&[major, minor, patch]) => Ok(Self {
                major,
                minor,
                patch,
            }),
            _ => Err(InvalidVersion(text.into())),
        }
    }
}

impl TryFrom<String> for Version {
    type Error = InvalidVersion;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        text.parse()
    }
}

impl From<Version> for String {
    fn from(version: Version) -> Self {
        version.to_string()
    }
}

/// A published release for one platform, as its signed file describes it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Release {
    pub version: Version,
    pub platform: String,
    /// The name of the download, never a path or a URL.
    pub file: String,
    /// The size of the download in bytes.
    pub size: u64,
    /// The hash of the download, in lowercase hex.
    pub sha256: String,
    pub notes: String,
}

impl Release {
    /// Whether the fields are safe to use: a file name of only
    /// `[A-Za-z0-9._-]` that does not start with a dot, 64 lowercase hex
    /// digits, and a size of 1 byte to 200 MiB.
    pub fn check(&self) -> Result<(), UpdateError> {
        let untrusted = |what: String| Err(UpdateError::Untrusted(what));
        let name_ok = |b: u8| b.is_ascii_alphanumeric() || b".-_".contains(&b);
        if self.file.is_empty() || self.file.starts_with('.') || !self.file.bytes().all(name_ok) {
            return untrusted(format!("Unsafe file name {:?}", self.file));
        }
        let hex = |b: u8| matches!(b, b'0'..=b'9' | b'a'..=b'f');
        if self.sha256.len() != 64 || !self.sha256.bytes().all(hex) {
            return untrusted(format!("Not a SHA-256 hash: {:?}", self.sha256));
        }
        if !(1..=MAX_SIZE).contains(&self.size) {
            return untrusted(format!("Impossible size: {} bytes", self.size));
        }
        Ok(())
    }
}

/// The user's choices about updating.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UpdateSettings {
    /// Look for a new version at every start, and daily while Datadam is open.
    pub check_updates: bool,
    /// Download and install a new version without asking.
    pub auto_update: bool,
}

impl Default for UpdateSettings {
    fn default() -> Self {
        Self {
            check_updates: true,
            auto_update: false,
        }
    }
}

/// Why this copy of Datadam cannot update itself. Display is the text for the
/// user.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Blocked {
    /// Built without a public key, so no release can be verified.
    NoKey,
    /// There are no releases for this system.
    Platform,
    /// A bare binary, not a `Datadam.app`.
    NotBundled,
    /// macOS runs a read-only copy, because the app was not moved by Finder.
    Translocated,
    /// The user may not write to this folder, which holds the app.
    NotWritable(String),
}

impl Blocked {
    /// Whether checking for a new version still makes sense: the user can
    /// get it by hand, or solve what is in the way.
    pub fn allows_check(&self) -> bool {
        matches!(self, Blocked::Translocated | Blocked::NotWritable(_))
    }
}

impl fmt::Display for Blocked {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            // Menu entries: at most 30 characters.
            Blocked::NoKey => f.write_str("Updates: no signing key"),
            Blocked::Platform => f.write_str("Updates: not on this system"),
            Blocked::NotBundled => f.write_str("Updates: only in Datadam.app"),
            Blocked::Translocated => f.write_str(
                "Move Datadam to your Applications folder with Finder and open it there to update",
            ),
            Blocked::NotWritable(folder) => write!(f, "You may not change {folder}"),
        }
    }
}

/// How far a download is, and whether to stop it. Shared between the
/// download and the screen.
#[derive(Debug, Default)]
pub struct Progress {
    done: AtomicU64,
    cancelled: AtomicBool,
}

impl Progress {
    /// Counts `n` more bytes.
    pub fn add(&self, n: u64) {
        self.done.fetch_add(n, Ordering::Relaxed);
    }

    /// The bytes downloaded so far.
    pub fn done(&self) -> u64 {
        self.done.load(Ordering::Relaxed)
    }

    /// Asks the download to stop.
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release() -> Release {
        Release {
            version: "0.2.0".parse().unwrap(),
            platform: "macos-arm64".into(),
            file: "Datadam-0.2.0-macos-arm64.zip".into(),
            size: 9_123_456,
            sha256: "0123456789abcdef".repeat(4),
            notes: "Faster".into(),
        }
    }

    #[test]
    fn versions_are_ordered_by_number() {
        let version = |text: &str| text.parse::<Version>().unwrap();
        assert!(version("0.10.0") > version("0.9.0"));
        assert!(version("1.0.0") > version("0.99.99"));
        assert!(version("0.1.10") > version("0.1.9"));
        assert_eq!(version("10.20.30").to_string(), "10.20.30");
    }

    #[test]
    fn only_three_plain_numbers_are_a_version() {
        for text in [
            "",
            "1",
            "1.2",
            "1.2.3.4",
            "v1.2.3",
            "1.2.3-beta",
            "1.2.3+4",
            "01.2.3",
            "1.02.3",
            "1.2.00",
            "1..3",
            "1.2.",
            " 1.2.3",
            "1.2.3\n",
            "+1.2.3",
            "-1.2.3",
            "1.2.x",
            "١.2.3",
            "99999999999999999999.0.0",
        ] {
            assert_eq!(text.parse::<Version>(), Err(InvalidVersion(text.into())));
        }
    }

    #[test]
    fn a_release_reads_its_version_as_text_and_ignores_unknown_fields() {
        let json = |version: &str| {
            format!(
                r#"{{"version":"{version}","platform":"macos-arm64","file":"a.zip","size":1,
                    "sha256":"ab","notes":"","later":true}}"#
            )
        };
        let release: Release = serde_json::from_str(&json("0.2.0")).unwrap();
        assert_eq!(
            release.version,
            Version {
                major: 0,
                minor: 2,
                patch: 0
            }
        );
        assert!(serde_json::from_str::<Release>(&json("v0.2.0")).is_err());
        let text = serde_json::to_string(&release).unwrap();
        assert!(text.contains(r#""version":"0.2.0""#), "{text}");
    }

    #[test]
    fn a_release_with_unsafe_fields_is_refused() {
        assert_eq!(release().check(), Ok(()));
        let refused = |change: fn(&mut Release)| {
            let mut release = release();
            change(&mut release);
            assert!(
                matches!(release.check(), Err(UpdateError::Untrusted(_))),
                "{release:?}"
            );
        };
        refused(|r| r.file = String::new());
        refused(|r| r.file = ".hidden.zip".into());
        refused(|r| r.file = "../up.zip".into());
        refused(|r| r.file = "a/b.zip".into());
        refused(|r| r.file = "a b.zip".into());
        refused(|r| r.file = "é.zip".into());
        refused(|r| r.sha256.truncate(63));
        refused(|r| r.sha256.push('0'));
        refused(|r| r.sha256 = r.sha256.to_uppercase());
        refused(|r| r.sha256 = "g".repeat(64));
        refused(|r| r.size = 0);
        refused(|r| r.size = 200 * 1024 * 1024 + 1);
    }

    #[test]
    fn the_smallest_and_largest_download_are_allowed() {
        for size in [1, 200 * 1024 * 1024] {
            let release = Release { size, ..release() };
            assert_eq!(release.check(), Ok(()));
        }
    }

    #[test]
    fn missing_settings_get_defaults_and_unknown_ones_are_ignored() {
        let settings: UpdateSettings =
            serde_json::from_str(r#"{"auto_update":true,"new":1}"#).unwrap();
        assert_eq!(
            settings,
            UpdateSettings {
                check_updates: true,
                auto_update: true,
            }
        );
    }

    /// Versions 0.1.0 and 0.2.0 also kept the time of the last check.
    #[test]
    fn settings_are_exchanged_with_the_first_versions() {
        #[derive(Debug, PartialEq, Default, Serialize, Deserialize)]
        #[serde(default)]
        struct First {
            check_updates: bool,
            auto_update: bool,
            last_check: Option<u64>,
        }
        let first = First {
            check_updates: false,
            auto_update: true,
            last_check: Some(1_800_000_000),
        };
        let ours = UpdateSettings {
            check_updates: false,
            auto_update: true,
        };
        let read: UpdateSettings =
            serde_json::from_str(&serde_json::to_string(&first).unwrap()).unwrap();
        assert_eq!(read, ours);
        let read: First = serde_json::from_str(&serde_json::to_string(&ours).unwrap()).unwrap();
        let last_check = None;
        assert_eq!(
            read,
            First {
                last_check,
                ..first
            }
        );
    }

    #[test]
    fn only_a_copy_in_the_wrong_place_can_still_check() {
        assert!(Blocked::Translocated.allows_check());
        assert!(Blocked::NotWritable("/Applications".into()).allows_check());
        for blocked in [Blocked::NoKey, Blocked::Platform, Blocked::NotBundled] {
            assert!(!blocked.allows_check(), "{blocked}");
            assert!(blocked.to_string().chars().count() <= 30, "{blocked}");
        }
    }

    #[test]
    fn progress_counts_up_and_can_be_cancelled() {
        let progress = Progress::default();
        progress.add(3);
        progress.add(4);
        assert_eq!(progress.done(), 7);
        assert!(!progress.is_cancelled());
        progress.cancel();
        assert!(progress.is_cancelled());
    }
}
