//! What happens before the window opens: installing an update that waits, and
//! reading what the app starts with. All of it may block.

use std::panic::{AssertUnwindSafe, catch_unwind};

use datadam_core::domain::{AppConfig, Blocked, FoundSettings, Version};
use datadam_core::error::UpdateError;
use datadam_core::ports::Ports;
use datadam_core::usecase::update::{StartStep, at_start};

use crate::{update_panicked, version};

/// What the app starts with.
#[derive(Debug, Clone)]
pub struct Start {
    pub config: AppConfig,
    /// Where the saved connections are kept, for the log.
    pub config_location: Option<String>,
    pub settings: FoundSettings,
    /// Why Datadam can't update itself.
    pub blocked: Option<Blocked>,
    /// Whether there is a file with licenses to open.
    pub licenses: bool,
}

impl Start {
    /// Reads it from `ports`. May block.
    pub fn load(ports: &Ports) -> Start {
        let blocked = ports
            .releases
            .ready()
            .and_then(|()| ports.installer.ready());
        Start {
            config: ports.config.load(),
            config_location: ports.config.location(),
            settings: ports.settings.load(),
            blocked: blocked.err(),
            licenses: ports.licenses.is_there(),
        }
    }
}

/// What the app hears first, about the start.
#[derive(Debug, Clone)]
pub enum First {
    /// The app runs.
    Started,
    /// The app runs, but the staged version could not be installed.
    StartFailed(UpdateError),
    /// The new version was installed at the start but did not open, so this
    /// one goes on.
    NotRelaunched(Version, UpdateError),
}

/// Installs a version that waits, before the window opens. Returns the first
/// thing to tell the app, or `None` when the new version runs and this process
/// is done. Nothing that goes wrong here, not even a panic, may keep the
/// window from opening. May block.
pub fn before_start(ports: &Ports) -> Option<First> {
    let installer = &*ports.installer;
    let settings = ports.settings.load().settings.updates;
    let step = caught(|| at_start(installer, &settings, version())).unwrap_or_else(|| {
        // As after any other failure: not again at every start.
        let _ = caught(|| installer.clean_up());
        StartStep::Failed(update_panicked())
    });
    match step {
        StartStep::Continue => Some(First::Started),
        StartStep::Failed(e) => Some(First::StartFailed(e)),
        StartStep::Relaunch(installed) => {
            match caught(|| installer.relaunch()).unwrap_or_else(|| Err(update_panicked())) {
                Ok(()) => None,
                Err(e) => Some(First::NotRelaunched(installed, e)),
            }
        }
    }
}

/// What `f` returns, or `None` when it panicked.
fn caught<T>(f: impl FnOnce() -> T) -> Option<T> {
    catch_unwind(AssertUnwindSafe(f)).ok()
}
