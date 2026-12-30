//! What is chosen in the View menu is still there at the next start.

use std::sync::Arc;

use datadam::app::updates::UpdateMessage;
use datadam::app::{App, Message, ThemeChoice};
use datadam_core::domain::Settings;
use datadam_core::error::ConfigError;
use datadam_core::ports::{Ports, SettingsStore};

/// Starts the app, lets it handle `messages`, and starts it again.
fn restarted_after<const N: usize>(ports: &Ports, messages: [Message; N]) -> App {
    let mut app = App::new(ports.clone());
    for message in messages {
        let _ = app.update(message);
    }
    App::new(ports.clone())
}

fn ports() -> Ports {
    datadam_core::testing::ports()
}

#[test]
fn the_first_start_follows_the_system_with_animations() {
    let app = App::new(ports());
    assert_eq!(app.theme, ThemeChoice::System);
    assert!(app.motion.enabled);
    assert!(!app.mono_grid);
}

#[test]
fn the_theme_is_remembered() {
    let ports = ports();
    for theme in [ThemeChoice::Dark, ThemeChoice::Light, ThemeChoice::System] {
        let app = restarted_after(&ports, [Message::SetTheme(theme)]);
        assert_eq!(app.theme, theme);
    }
}

#[test]
fn the_font_of_the_rows_is_remembered() {
    let ports = ports();
    assert!(restarted_after(&ports, [Message::ToggleMonoGrid]).mono_grid);
    assert!(!restarted_after(&ports, [Message::ToggleMonoGrid]).mono_grid);
}

#[test]
fn animations_stay_off_and_on() {
    let ports = ports();
    let app = restarted_after(&ports, [Message::ToggleAnimations]);
    assert!(!app.motion.enabled);
    let app = restarted_after(&ports, [Message::ToggleAnimations]);
    assert!(app.motion.enabled);
}

/// Both are in one file.
#[test]
fn choices_about_the_view_and_about_updating_keep_each_other() {
    let auto = || Message::Update(UpdateMessage::SetAuto(true));
    let dark = || Message::SetTheme(ThemeChoice::Dark);
    for messages in [[auto(), dark()], [dark(), auto()]] {
        let app = restarted_after(&ports(), messages);
        assert_eq!(app.theme, ThemeChoice::Dark);
        assert!(app.updates.updater.settings().auto_update);
    }
}

struct ReadOnly;

impl SettingsStore for ReadOnly {
    fn load(&self) -> Settings {
        Settings::default()
    }

    fn save(&self, _: &Settings) -> Result<(), ConfigError> {
        Err(ConfigError::Write("disk full".into()))
    }
}

#[test]
fn a_choice_that_cannot_be_saved_still_works_and_is_logged() {
    let mut app = App::new(Ports {
        settings: Arc::new(ReadOnly),
        ..ports()
    });
    let _ = app.update(Message::SetTheme(ThemeChoice::Dark));
    assert_eq!(app.theme, ThemeChoice::Dark);
    assert!(app.log.iter().any(|line| line.contains("disk full")));
}
