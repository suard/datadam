//! Errors that cross the ports. Adapters convert their own errors into these,
//! so the app can tell, say, a wrong password from a server that is gone.
//! The message is what the user sees.

use thiserror::Error;

/// A failure of the [`crate::ports::Database`] or
/// [`crate::ports::Connector`] port.
#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub enum DbError {
    /// The server refused the user name or password.
    #[error("{0}")]
    AccessDenied(String),
    /// The server could not be reached, or the connection dropped.
    #[error("{0}")]
    Unreachable(String),
    /// The server refused or failed a statement.
    #[error("{0}")]
    Query(String),
    /// What a statement expected is not there (e.g. a row that was deleted).
    #[error("{0}")]
    NotFound(String),
    #[error("{0}")]
    Other(String),
}

/// A failure of the [`crate::ports::SecretStore`] port.
#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub enum SecretError {
    /// There is no keychain to use, or it can't be reached.
    #[error("No keychain available ({0})")]
    Unavailable(String),
    #[error("Keychain error: {0}")]
    Other(String),
}

/// A failure of the [`crate::ports::ConfigStore`] port.
#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub enum ConfigError {
    #[error("No config directory found")]
    NoLocation,
    #[error("{0}")]
    Write(String),
}
