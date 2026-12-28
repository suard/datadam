//! The installer for systems that have no releases.

use std::path::PathBuf;

use datadam_core::domain::update::{Blocked, Release, Version};
use datadam_core::error::UpdateError;
use datadam_core::ports::Installer;

pub struct Unsupported;

impl Unsupported {
    pub fn system() -> Self {
        Self
    }
}

fn refused<T>() -> Result<T, UpdateError> {
    Err(UpdateError::Install(Blocked::Platform.to_string()))
}

impl Installer for Unsupported {
    fn ready(&self) -> Result<(), Blocked> {
        Err(Blocked::Platform)
    }

    fn begin(&self, _: &Release) -> Result<PathBuf, UpdateError> {
        refused()
    }

    fn stage(&self, _: &Release) -> Result<(), UpdateError> {
        refused()
    }

    fn staged(&self) -> Option<Version> {
        None
    }

    fn install(&self) -> Result<Version, UpdateError> {
        refused()
    }

    fn relaunch(&self) -> Result<(), UpdateError> {
        refused()
    }

    fn clean_up(&self) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn updating_is_blocked_by_the_platform() {
        let installer = Unsupported::system();
        assert_eq!(installer.ready(), Err(Blocked::Platform));
        assert_eq!(installer.staged(), None);
        assert!(installer.install().is_err());
    }
}
