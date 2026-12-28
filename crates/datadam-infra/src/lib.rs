//! Adapters to the operating system: the keychain behind
//! [`datadam_core::ports::SecretStore`] and the config file behind
//! [`datadam_core::ports::ConfigStore`].

pub mod config_file;
pub mod envelope;
pub mod keychain;

pub use config_file::FileConfigStore;
pub use keychain::KeyringStore;
