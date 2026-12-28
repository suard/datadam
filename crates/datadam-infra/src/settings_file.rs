//! The user's settings as JSON, beside the saved connections. An older
//! Datadam does not know this file and leaves it alone.

use std::path::PathBuf;

use anyhow::Result;

use datadam_core::domain::Settings;
use datadam_core::error::ConfigError;
use datadam_core::ports::SettingsStore;

use crate::private_file;

/// The settings as a JSON file.
pub struct FileSettingsStore {
    path: Option<PathBuf>,
}

impl FileSettingsStore {
    /// `settings.json` in the OS config directory.
    pub fn system() -> Self {
        Self::at(private_file::in_config_dir("settings.json"))
    }

    /// A store at `path`; with `None` nothing is read or saved.
    pub fn at(path: Option<PathBuf>) -> Self {
        Self { path }
    }
}

impl SettingsStore for FileSettingsStore {
    fn load(&self) -> Settings {
        let Some(path) = &self.path else {
            return Settings::default();
        };
        match std::fs::read_to_string(path) {
            Ok(text) => serde_json::from_str(&text).unwrap_or_else(|e| {
                eprintln!("Could not read {}: {e}", path.display());
                Settings::default()
            }),
            Err(_) => Settings::default(),
        }
    }

    fn save(&self, settings: &Settings) -> Result<(), ConfigError> {
        let path = self.path.as_ref().ok_or(ConfigError::NoLocation)?;
        let save = || -> Result<()> {
            private_file::write(path, &serde_json::to_string_pretty(settings)?)
        };
        save().map_err(|e| ConfigError::Write(format!("{e:#}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config_file::FileConfigStore;
    use crate::testing::TempDir;
    use datadam_core::domain::AppConfig;
    use datadam_core::ports::ConfigStore;

    #[test]
    fn settings_round_trip_in_a_private_file() {
        let dir = TempDir::new();
        let path = dir.path().join("config").join("settings.json");
        let store = FileSettingsStore::at(Some(path.clone()));
        let settings = Settings {
            check_updates: false,
            auto_update: true,
            last_check: Some(1_800_000_000),
        };
        store.save(&settings).unwrap();
        store.save(&settings).unwrap();
        assert_eq!(store.load(), settings);
        assert!(!path.with_extension("json.tmp").exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    #[test]
    fn a_missing_or_broken_file_gives_the_defaults() {
        let dir = TempDir::new();
        let path = dir.path().join("settings.json");
        let store = FileSettingsStore::at(Some(path.clone()));
        assert_eq!(store.load(), Settings::default());
        std::fs::write(&path, "{ broken").unwrap();
        assert_eq!(store.load(), Settings::default());
    }

    #[test]
    fn a_file_of_another_version_keeps_what_is_known() {
        let dir = TempDir::new();
        let path = dir.path().join("settings.json");
        std::fs::write(&path, r#"{"auto_update":true,"theme":"dark"}"#).unwrap();
        let settings = FileSettingsStore::at(Some(path)).load();
        assert!(settings.auto_update && settings.check_updates);
        assert_eq!(settings.last_check, None);
    }

    #[test]
    fn without_a_location_nothing_is_saved() {
        let store = FileSettingsStore::at(None);
        assert_eq!(store.load(), Settings::default());
        let saved = store.save(&Settings::default());
        assert_eq!(saved, Err(ConfigError::NoLocation));
    }

    #[test]
    fn saving_settings_leaves_the_connections_alone() {
        let dir = TempDir::new();
        let connections = dir.path().join("connections.json");
        let config = FileConfigStore::at(Some(connections.clone()));
        config.save(&AppConfig::default()).unwrap();
        let before = std::fs::read(&connections).unwrap();
        let store = FileSettingsStore::at(Some(dir.path().join("settings.json")));
        store.save(&Settings::default()).unwrap();
        assert_eq!(std::fs::read(&connections).unwrap(), before);
    }
}
