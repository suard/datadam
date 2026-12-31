//! The user's choices that are kept for the next start.

use serde::{Deserialize, Serialize};

use super::update::UpdateSettings;

/// Everything in the settings file, where the parts are side by side. Each
/// part has one owner in the app; they only come together to be saved.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    #[serde(flatten)]
    pub updates: UpdateSettings,
    #[serde(flatten)]
    pub view: ViewSettings,
}

/// The settings as they were found.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FoundSettings {
    pub settings: Settings,
    pub problem: Option<SettingsProblem>,
}

/// Why saved settings are not used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SettingsProblem {
    /// None of them could be read, for this reason.
    Unreadable(String),
    /// The values with these names mean nothing. The others are used.
    Values(Vec<String>),
}

/// The user's choices in the View menu.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ViewSettings {
    pub theme: ThemeChoice,
    /// A result is in the monospaced font.
    pub mono_grid: bool,
    pub animations: bool,
}

impl Default for ViewSettings {
    fn default() -> Self {
        Self {
            theme: ThemeChoice::System,
            mono_grid: false,
            animations: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThemeChoice {
    Light,
    Dark,
    /// Also for a theme this version does not know: an error would lose every
    /// other setting too.
    #[serde(other)]
    System,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_file_is_flat() {
        let json = serde_json::to_value(Settings::default()).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "check_updates": true,
                "auto_update": false,
                "theme": "system",
                "mono_grid": false,
                "animations": true,
            })
        );
    }

    /// Versions up to 0.6.0 only kept the choices about updating.
    #[test]
    fn a_file_without_the_view_gets_its_defaults() {
        let json = r#"{"check_updates":false,"auto_update":true}"#;
        let settings: Settings = serde_json::from_str(json).unwrap();
        assert!(settings.updates.auto_update && !settings.updates.check_updates);
        assert_eq!(settings.view, ViewSettings::default());
    }

    #[test]
    fn an_unknown_theme_does_not_lose_the_other_choices() {
        let json = r#"{"auto_update":true,"theme":"sepia","mono_grid":true}"#;
        let settings: Settings = serde_json::from_str(json).unwrap();
        assert_eq!(settings.view.theme, ThemeChoice::System);
        assert!(settings.updates.auto_update && settings.view.mono_grid);
    }
}
