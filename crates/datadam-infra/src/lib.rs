//! Adapters to the operating system: the keychain behind
//! [`datadam_core::ports::SecretStore`], on macOS together with a file of
//! encrypted passwords ([`EncryptedStore`]), and files behind
//! [`datadam_core::ports::ConfigStore`] and
//! [`datadam_core::ports::SettingsStore`], the saved queries behind
//! [`datadam_core::ports::QueryStore`], and exports behind
//! [`datadam_core::ports::ExportFiles`].
//!
//! And for updating: releases on GitHub behind
//! [`datadam_core::ports::ReleaseSource`], and [`SystemInstaller`] behind
//! [`datadam_core::ports::Installer`].
//!
//! [`BundledLicenses`] is the file behind
//! [`datadam_core::ports::LicenseFile`].

pub mod config_file;
pub mod envelope;
pub mod export_files;
pub mod keychain;
#[cfg(target_os = "macos")]
pub mod keychain_items;
pub mod license_file;
#[cfg(target_os = "macos")]
pub mod mac_app;
mod password_file;
pub mod password_store;
mod private_file;
pub mod query_file;
pub mod releases;
pub mod settings_file;
#[cfg(test)]
mod testing;
pub mod unsupported;

pub use config_file::FileConfigStore;
pub use export_files::DiskExports;
pub use keychain::KeyringStore;
#[cfg(not(target_os = "macos"))]
pub use keychain::KeyringStore as SystemSecretStore;
#[cfg(target_os = "macos")]
pub use keychain_items::MacKeychain;
pub use license_file::BundledLicenses;
#[cfg(target_os = "macos")]
pub use mac_app::MacInstaller as SystemInstaller;
pub use password_store::EncryptedStore;
#[cfg(target_os = "macos")]
pub use password_store::EncryptedStore as SystemSecretStore;
pub use query_file::FileQueryStore;
pub use releases::GitHubReleases;
pub use settings_file::FileSettingsStore;
#[cfg(not(target_os = "macos"))]
pub use unsupported::Unsupported as SystemInstaller;
