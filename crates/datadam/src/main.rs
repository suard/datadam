use std::path::{Path, PathBuf};
use std::sync::Arc;

use datadam::app::App;
use datadam::app::connector::DriverConnector;
use datadam::ui::style;
use datadam_core::domain::{Blocked, Progress, Release, Settings, Version};
use datadam_core::error::{ConfigError, UpdateError};
use datadam_core::ports::{Installer, Ports, ReleaseSource, SettingsStore};
use datadam_infra::{FileConfigStore, KeyringStore};
use datadam_mysql::MySqlConnector;
use datadam_postgres::PgConnector;
use iced::{Size, window};

/// The adapters the app runs with: the only place they are chosen.
fn ports() -> Ports {
    Ports {
        connector: Arc::new(DriverConnector {
            mysql: Arc::new(MySqlConnector),
            postgres: Arc::new(PgConnector),
        }),
        secrets: Arc::new(KeyringStore),
        config: Arc::new(FileConfigStore::system()),
        releases: Arc::new(NoUpdates),
        installer: Arc::new(NoUpdates),
        settings: Arc::new(NoUpdates),
    }
}

/// Stands in for the update adapters until they exist: updating is blocked
/// and settings are not kept.
struct NoUpdates;

impl NoUpdates {
    fn refuse<T>() -> Result<T, UpdateError> {
        Err(UpdateError::Install("This build cannot update".into()))
    }
}

impl ReleaseSource for NoUpdates {
    fn ready(&self) -> Result<(), Blocked> {
        Err(Blocked::NoKey)
    }

    fn latest(&self) -> Result<Release, UpdateError> {
        Self::refuse()
    }

    fn fetch(&self, _: &Release, _: &Path, _: &Progress) -> Result<(), UpdateError> {
        Self::refuse()
    }
}

impl Installer for NoUpdates {
    fn ready(&self) -> Result<(), Blocked> {
        Err(Blocked::NoKey)
    }

    fn begin(&self, _: &Release) -> Result<PathBuf, UpdateError> {
        Self::refuse()
    }

    fn stage(&self, _: &Release) -> Result<(), UpdateError> {
        Self::refuse()
    }

    fn staged(&self) -> Option<Version> {
        None
    }

    fn install(&self) -> Result<Version, UpdateError> {
        Self::refuse()
    }

    fn relaunch(&self) -> Result<(), UpdateError> {
        Self::refuse()
    }

    fn clean_up(&self) {}
}

impl SettingsStore for NoUpdates {
    fn load(&self) -> Settings {
        Settings::default()
    }

    fn save(&self, _: &Settings) -> Result<(), ConfigError> {
        Err(ConfigError::NoLocation)
    }
}

fn main() -> iced::Result {
    iced::application(|| App::new(ports()), App::update, App::view)
        .title(App::title)
        .theme(App::theme)
        .subscription(App::subscription)
        .settings(style::settings())
        .window(window::Settings {
            size: Size::new(1280.0, 800.0),
            min_size: Some(Size::new(800.0, 500.0)),
            icon: window::icon::from_rgba(style::ICON_RGBA.to_vec(), 128, 128).ok(),
            ..window::Settings::default()
        })
        // Close requests go through `App::update`, which disconnects first.
        .exit_on_close_request(false)
        .run()
}
