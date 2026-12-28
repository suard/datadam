//! Adapters to the operating system: the keychain behind
//! [`datadam_core::ports::SecretStore`] and the config file behind
//! [`datadam_core::ports::ConfigStore`].

pub mod config_file;
pub mod envelope;
pub mod keychain;
pub mod releases;
#[cfg(test)]
mod testing;

pub use config_file::FileConfigStore;
pub use keychain::KeyringStore;
pub use releases::GitHubReleases;
