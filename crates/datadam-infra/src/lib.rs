//! Adapters to the operating system: the keychain behind
//! [`datadam_core::ports::SecretStore`] and the config file behind
//! [`datadam_core::ports::ConfigStore`].
//!
//! And for updating: releases on GitHub behind
//! [`datadam_core::ports::ReleaseSource`], and [`SystemInstaller`] behind
//! [`datadam_core::ports::Installer`].

pub mod config_file;
pub mod envelope;
pub mod keychain;
#[cfg(target_os = "macos")]
pub mod mac_app;
pub mod releases;
#[cfg(test)]
mod testing;
pub mod unsupported;

pub use config_file::FileConfigStore;
pub use keychain::KeyringStore;
#[cfg(target_os = "macos")]
pub use mac_app::MacInstaller as SystemInstaller;
pub use releases::GitHubReleases;
#[cfg(not(target_os = "macos"))]
pub use unsupported::Unsupported as SystemInstaller;
