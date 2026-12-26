use std::sync::Arc;

use datadam::app::App;
use datadam::app::connector::DriverConnector;
use datadam::ui::style;
use datadam_core::ports::Ports;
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
