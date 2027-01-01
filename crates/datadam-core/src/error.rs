//! Errors that cross the ports. Adapters convert their own errors into these,
//! so the app can tell, say, a wrong password from a server that is gone.
//! The message is what the user sees.

use thiserror::Error;

use crate::domain::QueryRefused;
use crate::domain::failure::ServerError;
use crate::domain::update::Version;
use crate::ports::CHANGES_SOMETHING;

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
    Query(ServerError),
    /// The server stopped a statement at its time limit.
    #[error("{0}")]
    TimedOut(String),
    /// A query that has to run again never may.
    #[error("{0}")]
    OnlyOnce(OnlyOnce),
    /// What a statement expected is not there (e.g. a row that was deleted).
    #[error("{0}")]
    NotFound(String),
    #[error("{0}")]
    Other(String),
}

impl From<DbError> for ServerError {
    /// With all that the server said, when it was the server.
    fn from(e: DbError) -> Self {
        match e {
            DbError::Query(e) => e,
            e => e.to_string().into(),
        }
    }
}

/// Why a query can't run again for more of its rows, however often it is tried.
#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub enum OnlyOnce {
    #[error("{}", CHANGES_SOMETHING)]
    ChangesSomething,
    /// The session that it ran on is gone. The text says what that means.
    #[error("{0}")]
    SessionClosed(String),
}

/// A failure of the [`crate::ports::SecretStore`] port.
#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub enum SecretError {
    /// There is no keychain to use, or it can't be reached.
    #[error("No keychain available ({0})")]
    Unavailable(String),
    /// There was a saved password, but it can't be read anymore.
    #[error(
        "The saved password can't be opened anymore; save it again in the connection's settings"
    )]
    Lost,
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

/// A failure of the [`crate::ports::ExportFiles`] port.
#[derive(Clone, Debug, Error, PartialEq, Eq)]
#[error("{0}")]
pub struct ExportError(pub String);

/// A failure of the [`crate::ports::QueryStore`] port.
#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub enum QueryError {
    /// The rules do not allow it. Nothing was changed.
    #[error("{0}")]
    Refused(QueryRefused),
    /// The file could not be read or written. Nothing was changed.
    #[error("{0}")]
    Failed(String),
}

/// A failure of the [`crate::ports::LicenseFile`] port.
#[derive(Clone, Debug, Error, PartialEq, Eq)]
#[error("{0}")]
pub struct OpenError(pub String);

/// A failure of the [`crate::ports::ReleaseSource`] or
/// [`crate::ports::Installer`] port. The texts leave out the technical
/// details that some of them carry: those are for the log.
#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub enum UpdateError {
    /// No answer from the server.
    #[error("The update server could not be reached")]
    Unreachable(String),
    /// The server answered that there is no release (404).
    #[error("No release has been published yet")]
    NoRelease,
    /// Any other unexpected answer.
    #[error("The update server gave an unexpected answer")]
    Server(String),
    /// The signature, hash, size, platform, version or identity is wrong.
    #[error("The download could not be verified, so it was not installed")]
    Untrusted(String),
    /// The user stopped the download.
    #[error("The update was cancelled")]
    Cancelled,
    #[error("There is not enough disk space")]
    DiskFull,
    /// Another running Datadam holds the update lock.
    #[error("Another Datadam is updating")]
    Busy,
    /// The app on disk is this version, which is as new or newer. It was
    /// probably installed by another running Datadam.
    #[error("Datadam {0} is already installed")]
    AlreadyInstalled(Version),
    /// Unpacking, replacing or starting the app failed.
    #[error("{0}")]
    Install(String),
}

impl UpdateError {
    /// The text for the log: the one for the user, with the technical details
    /// when there are any.
    pub fn details(&self) -> String {
        match self {
            UpdateError::Unreachable(e) | UpdateError::Server(e) | UpdateError::Untrusted(e) => {
                format!("{self} ({e})")
            }
            _ => self.to_string(),
        }
    }
}
