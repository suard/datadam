//! Background worker: it owns the ports, and all database I/O runs as async
//! tasks on the tokio runtime, so the UI thread never blocks. Work on many rows
//! or on SQL of any length is in `jobs`. The UI sends [`Request`]s and gets a [`Response`] back as a
//! message.
//!
//! What has to happen before the window opens is in [`Start`] and
//! [`before_start`].

use std::any::Any;
use std::panic::AssertUnwindSafe;
use std::sync::Arc;
use std::time::Duration;

use datadam_core::domain::Bin;
use datadam_core::domain::Version;
use datadam_core::error::{DbError, OpenError, SecretError, UpdateError};
use datadam_core::ports::{
    Connector, ExportFiles, Installer, LicenseFile, Ports, ReleaseSource, SecretStore,
};

use futures_util::FutureExt;

use conns::Conns;
use handle::handle;
use queries::Queries;
use saving::Saving;
use sessions::SessionMap;

mod connector;
mod conns;
mod data;
mod handle;
mod jobs;
mod message;
mod queries;
mod results;
mod saving;
mod sessions;
mod start;

pub use connector::DriverConnector;
pub use jobs::{Analysis, LoadedExport, Pick, TextOf};
pub use message::{EditError, NoPassword, Request, Response, SessionDatabase};
pub use queries::ChangeFailed;
pub use results::Results;
pub use saving::Saved;
pub use start::{First, Start, before_start};

/// The version of this program.
pub fn version() -> Version {
    env!("CARGO_PKG_VERSION")
        .parse()
        .expect("the workspace version is major.minor.patch")
}

pub type TabId = u64;

/// Starts the thread that frees what the app is done with.
fn freeing() -> Bin {
    let (bin, thrown_away) = Bin::new();
    // Without the thread nobody receives, and all is freed in place.
    let _ = std::thread::Builder::new()
        .name("freeing".into())
        .spawn(move || thrown_away.into_iter().for_each(drop));
    bin
}

/// What the user hears of something that panicked.
const PANICKED: &str = "Something went wrong in Datadam";

/// How long closing a connection may take before we give up on it.
const CLOSE_TIMEOUT: Duration = Duration::from_secs(2);

/// Owns the open connections. [`Worker::run`] turns a [`Request`] into a
/// future that the UI runtime executes off the UI thread.
pub struct Worker(Env);

/// What a request runs with.
#[derive(Clone)]
struct Env {
    conns: Conns,
    sessions: SessionMap,
    connector: Arc<dyn Connector>,
    secrets: Arc<dyn SecretStore>,
    releases: Arc<dyn ReleaseSource>,
    installer: Arc<dyn Installer>,
    exports: Arc<dyn ExportFiles>,
    licenses: Arc<dyn LicenseFile>,
    queries: Queries,
    bin: Bin,
    saving: Saving,
    /// Held by the job that uses the update folder: one at a time, in order.
    installing: Arc<tokio::sync::Mutex<()>>,
}

impl Worker {
    pub fn new(ports: Ports) -> Self {
        Self(Env {
            conns: Conns::default(),
            sessions: SessionMap::default(),
            connector: ports.connector,
            secrets: ports.secrets,
            releases: ports.releases,
            installer: ports.installer,
            exports: ports.exports,
            licenses: ports.licenses,
            queries: Queries::new(ports.queries),
            bin: freeing(),
            saving: Saving::new(ports.config, ports.settings),
            installing: Arc::default(),
        })
    }

    /// Frees what takes long to free, on another thread.
    pub fn free(&self, data: impl Any + Send) {
        self.0.bin.free(data);
    }

    pub fn run(&self, req: Request) -> impl Future<Output = Response> + Send + 'static {
        handle(req, self.0.clone())
    }
}

/// Runs a blocking keychain call off the async runtime's threads. The app waits for
/// an answer, also when the call panics.
async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, SecretError> + Send + 'static,
) -> Result<T, SecretError> {
    let done = tokio::task::spawn_blocking(f).await;
    done.unwrap_or_else(|_| Err(SecretError::Other(PANICKED.into())))
}

/// Opens the file with the licenses. Always gives an answer, as [`blocking`].
async fn open_licenses(licenses: Arc<dyn LicenseFile>) -> Result<(), OpenError> {
    let done = tokio::task::spawn_blocking(move || licenses.open()).await;
    done.unwrap_or_else(|_| Err(OpenError(PANICKED.into())))
}

/// Runs a blocking update call that changes the app on disk or starts it:
/// quitting waits for it. It has the update folder to itself, once `installing` is
/// free. It always gives an answer, also when the call panics: the app waits for one.
async fn updating<T: Send + 'static>(
    installing: Arc<tokio::sync::Mutex<()>>,
    f: impl FnOnce() -> Result<T, UpdateError> + Send + 'static,
) -> Result<T, UpdateError> {
    let turn = installing.lock_owned().await;
    let done = tokio::task::spawn_blocking(move || {
        let _turn = turn;
        f()
    });
    done.await.unwrap_or_else(|_| Err(update_panicked()))
}

/// Like [`updating`], for calls that wait for the network: quitting does not wait
/// until that gives up. It takes no turn.
async fn downloading<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, UpdateError> + Send + 'static,
) -> Result<T, UpdateError> {
    let done = jobs::on_own_thread("update", f).await;
    done.unwrap_or_else(|| Err(update_panicked()))
}

/// What the user hears when an update call panicked.
fn update_panicked() -> UpdateError {
    UpdateError::Install(PANICKED.into())
}

fn err(e: DbError) -> String {
    e.to_string()
}

/// Asks a driver something. When it panics, that is the error.
async fn asked<T>(question: impl Future<Output = Result<T, DbError>>) -> Result<T, DbError> {
    finished(question).await.0
}

/// Like [`asked`]. Also says for [`after_run`] whether the server was unreachable,
/// and `None` when it panicked.
async fn finished<T>(
    what: impl Future<Output = Result<T, DbError>>,
) -> (Result<T, DbError>, Option<bool>) {
    match AssertUnwindSafe(what).catch_unwind().await {
        Ok(result) => {
            let unreachable = matches!(result, Err(DbError::Unreachable(_)));
            (result, Some(unreachable))
        }
        Err(_) => (Err(DbError::Other(PANICKED.into())), None),
    }
}

/// Waits for something of which only the end counts, also when that is a panic.
async fn caught(what: impl Future) {
    let _ = AssertUnwindSafe(what).catch_unwind().await;
}

#[cfg(test)]
mod tests;
