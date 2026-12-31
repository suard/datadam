//! What is chosen in the View menu is still there at the next start.

mod window;

use std::sync::Arc;

use datadam::app::updates::UpdateMessage;
use datadam::app::{App, Message, ThemeChoice};
use datadam::ui::style;
use datadam::ui::text_width::measure;
use datadam_core::domain::{FoundSettings, Settings, SettingsProblem};
use datadam_core::error::ConfigError;
use datadam_core::ports::{Ports, SettingsStore};
use window::{Window, app_with, settle};

/// Starts the app, lets it handle `messages`, and starts it again.
async fn restarted_after<const N: usize>(ports: &Ports, messages: [Message; N]) -> App {
    let mut app = app_with(ports.clone());
    for message in messages {
        settle(&mut app, message).await;
    }
    app_with(ports.clone())
}

fn ports() -> Ports {
    datadam_core::testing::ports()
}

#[test]
fn the_first_start_follows_the_system_with_animations() {
    let app = app_with(ports());
    assert_eq!(app.theme, ThemeChoice::System);
    assert!(app.motion.enabled);
    assert!(!app.mono_grid);
}

#[tokio::test]
async fn the_theme_is_remembered() {
    let ports = ports();
    for theme in [ThemeChoice::Dark, ThemeChoice::Light, ThemeChoice::System] {
        let app = restarted_after(&ports, [Message::SetTheme(theme)]).await;
        assert_eq!(app.theme, theme);
    }
}

#[tokio::test]
async fn the_font_of_the_rows_is_remembered() {
    let ports = ports();
    assert!(
        restarted_after(&ports, [Message::ToggleMonoGrid])
            .await
            .mono_grid
    );
    assert!(
        !restarted_after(&ports, [Message::ToggleMonoGrid])
            .await
            .mono_grid
    );
}

#[tokio::test]
async fn animations_stay_off_and_on() {
    let ports = ports();
    let app = restarted_after(&ports, [Message::ToggleAnimations]).await;
    assert!(!app.motion.enabled);
    let app = restarted_after(&ports, [Message::ToggleAnimations]).await;
    assert!(app.motion.enabled);
}

/// Both are in one file.
#[tokio::test]
async fn choices_about_the_view_and_about_updating_keep_each_other() {
    let auto = || Message::Update(UpdateMessage::SetAuto(true));
    let dark = || Message::SetTheme(ThemeChoice::Dark);
    for messages in [[auto(), dark()], [dark(), auto()]] {
        let app = restarted_after(&ports(), messages).await;
        assert_eq!(app.theme, ThemeChoice::Dark);
        assert!(app.updates.updater.settings().auto_update);
    }
}

struct ReadOnly;

impl SettingsStore for ReadOnly {
    fn load(&self) -> FoundSettings {
        FoundSettings::default()
    }

    fn save(&self, _: &Settings) -> Result<Option<String>, ConfigError> {
        Err(ConfigError::Write("disk full".into()))
    }
}

/// A file with something wrong in it, and where it is kept after a save.
struct Wrong(SettingsProblem, Option<&'static str>);

impl SettingsStore for Wrong {
    fn load(&self) -> FoundSettings {
        FoundSettings {
            settings: Settings::default(),
            problem: Some(self.0.clone()),
        }
    }

    fn save(&self, _: &Settings) -> Result<Option<String>, ConfigError> {
        Ok(self.1.map(String::from))
    }
}

fn started_with(problem: SettingsProblem, kept: Option<&'static str>) -> App {
    app_with(Ports {
        settings: Arc::new(Wrong(problem, kept)),
        ..ports()
    })
}

#[tokio::test]
async fn settings_that_could_not_be_read_are_said_to_be_kept() {
    let problem = SettingsProblem::Unreadable("settings.json: cut off".into());
    let mut app = started_with(problem, Some("/config/old.json"));
    assert_eq!(app.toasts.len(), 1);
    let toast = &app.toasts[0];
    assert_eq!(toast.title, "Your settings could not be read");
    assert!(toast.body.contains("kept") && !toast.body.ends_with('…'));
    let logged = |app: &App, text: &str| app.log.iter().any(|line| line.contains(text));
    assert!(logged(&app, "settings.json: cut off"));

    settle(&mut app, Message::SetTheme(ThemeChoice::Dark)).await;
    assert_eq!(app.toasts.len(), 1, "it is said once");
    assert!(logged(&app, "kept as /config/old.json"));
}

#[test]
fn the_whole_notification_about_unreadable_settings_is_in_view() {
    let mut app = started_with(SettingsProblem::Unreadable("cut off".into()), None);
    app.motion.enabled = false;
    let body = app.toasts[0].body.clone();
    let window = Window::new(app, (800.0, 500.0));
    let seen = window.bounds(&body).expect("the text");
    // The card is 16 from the edge of the window, and its text 10 from its own.
    let room = 800.0 - 26.0 - seen.x;
    let all = measure(&body, style::size::SMALL, style::SANS, room);
    // The space below the letters of the last line may be outside the card.
    assert!(all.height < seen.height + 2.0, "{seen:?} of {all:?}");
}

#[test]
fn a_value_that_means_nothing_is_named() {
    let problem = SettingsProblem::Values(vec!["mono_grid".into()]);
    let app = started_with(problem, None);
    assert_eq!(app.toasts.len(), 1);
    assert!(app.toasts[0].body.contains("mono_grid"));
    assert!(app_with(ports()).toasts.is_empty(), "nothing is wrong here");
}

#[tokio::test]
async fn a_choice_that_cannot_be_saved_still_works_and_is_logged() {
    let mut app = app_with(Ports {
        settings: Arc::new(ReadOnly),
        ..ports()
    });
    settle(&mut app, Message::SetTheme(ThemeChoice::Dark)).await;
    assert_eq!(app.theme, ThemeChoice::Dark);
    assert!(app.log.iter().any(|line| line.contains("disk full")));
}
