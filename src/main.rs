use datadam::app::App;
use datadam::ui::style;
use iced::{Size, window};

fn main() -> iced::Result {
    iced::application(App::new, App::update, App::view)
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
