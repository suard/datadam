use std::sync::Arc;

use datadam::app::{App, Message};
use datadam::ui::style;
use datadam::worker::{DriverConnector, Start, Worker, before_start};
use datadam_core::ports::Ports;
use datadam_infra::{
    BundledLicenses, DiskExports, FileConfigStore, FileQueryStore, FileSettingsStore,
    GitHubReleases, SystemInstaller, SystemSecretStore,
};
use datadam_mysql::MySqlConnector;
use datadam_postgres::PgConnector;
use iced::{Size, Task, window};

/// The adapters the app runs with: the only place they are chosen.
fn ports() -> Ports {
    Ports {
        connector: Arc::new(DriverConnector {
            mysql: Arc::new(MySqlConnector),
            postgres: Arc::new(PgConnector),
        }),
        secrets: Arc::new(SystemSecretStore::system()),
        config: Arc::new(FileConfigStore::system()),
        releases: Arc::new(GitHubReleases::system()),
        installer: Arc::new(SystemInstaller::system()),
        settings: Arc::new(FileSettingsStore::system()),
        exports: Arc::new(DiskExports),
        licenses: Arc::new(BundledLicenses::system()),
        queries: Arc::new(FileQueryStore::system()),
    }
}

fn main() -> iced::Result {
    let ports = ports();
    // A new version that waits is installed first, and runs instead.
    let Some(first) = before_start(&ports) else {
        return Ok(());
    };
    let start = Start::load(&ports);
    let boot = move || {
        // As a message, not a call: `App::update` must only run once the
        // application has launched.
        let first = Task::done(Message::Update(first.clone().into()));
        let worker = Worker::new(ports.clone());
        (App::new(worker, start.clone()), first)
    };
    iced::application(boot, App::update, App::view)
        .title(App::title)
        .theme(App::theme)
        .subscription(App::subscription)
        .settings(style::settings())
        .window(window::Settings {
            size: Size::new(1280.0, 800.0),
            min_size: Some(Size::new(800.0, 500.0)),
            icon: window::icon::from_rgba(style::ICON_RGBA.to_vec(), 128, 128).ok(),
            // The name of `datadam.desktop`: how a Linux desktop finds the
            // icon and the name that go with the window.
            #[cfg(target_os = "linux")]
            platform_specific: window::settings::PlatformSpecific {
                application_id: "datadam".to_owned(),
                ..Default::default()
            },
            ..window::Settings::default()
        })
        // Close requests go through `App::update`, which disconnects first.
        .exit_on_close_request(false)
        .run()
}
