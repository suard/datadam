//! Adapters to the operating system: the keychain behind
//! [`datadam_core::ports::SecretStore`], and files behind
//! [`datadam_core::ports::ConfigStore`] and
//! [`datadam_core::ports::SettingsStore`].

pub mod config_file;
pub mod envelope;
pub mod keychain;
mod private_file;
pub mod settings_file;
#[cfg(test)]
mod testing;

pub use config_file::FileConfigStore;
pub use keychain::KeyringStore;
pub use settings_file::FileSettingsStore;
