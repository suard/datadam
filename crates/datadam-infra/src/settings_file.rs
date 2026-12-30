//! The user's settings as JSON, beside the saved connections. An older
//! Datadam does not know this file and leaves it alone.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::Result;
use serde_json::{Map, Value};

use datadam_core::domain::{FoundSettings, Settings, SettingsProblem};
use datadam_core::error::ConfigError;
use datadam_core::ports::SettingsStore;

use crate::private_file;

/// The settings as a JSON file.
pub struct FileSettingsStore {
    path: Option<PathBuf>,
    /// The defaults are in use because the file could not be read. A save keeps
    /// the file then, also when it was repaired in the meantime.
    unread: AtomicBool,
}

impl FileSettingsStore {
    /// `settings.json` in the OS config directory.
    pub fn system() -> Self {
        Self::at(private_file::in_config_dir("settings.json"))
    }

    /// A store at `path`; with `None` nothing is read or saved.
    pub fn at(path: Option<PathBuf>) -> Self {
        Self {
            path,
            unread: AtomicBool::new(false),
        }
    }
}

/// What is in the file. A value that means nothing costs only itself.
fn read(path: &Path) -> Result<FoundSettings> {
    let text = match std::fs::read_to_string(path) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(FoundSettings::default()),
        text => text?,
    };
    // There is nothing to lose in an empty file.
    if text.trim().is_empty() {
        return Ok(FoundSettings::default());
    }
    let mut values: Map<String, Value> = serde_json::from_str(&text)?;
    let mut wrong = Vec::new();
    values.retain(|name, value| {
        let alone = Map::from_iter([(name.clone(), value.clone())]);
        let good = serde_json::from_value::<Settings>(alone.into()).is_ok();
        if !good {
            wrong.push(name.clone());
        }
        good
    });
    Ok(FoundSettings {
        settings: serde_json::from_value(values.into())?,
        problem: (!wrong.is_empty()).then_some(SettingsProblem::Values(wrong)),
    })
}

impl SettingsStore for FileSettingsStore {
    fn load(&self) -> FoundSettings {
        let Some(path) = &self.path else {
            return FoundSettings::default();
        };
        let found = read(path);
        self.unread.store(found.is_err(), Ordering::Relaxed);
        found.unwrap_or_else(|e| {
            let why = format!("{}: {e:#}", path.display());
            FoundSettings {
                problem: Some(SettingsProblem::Unreadable(why)),
                ..FoundSettings::default()
            }
        })
    }

    fn save(&self, settings: &Settings) -> Result<Option<String>, ConfigError> {
        let path = self.path.as_ref().ok_or(ConfigError::NoLocation)?;
        let save = || -> Result<Option<String>> {
            let unread = self.unread.load(Ordering::Relaxed) && path.symlink_metadata().is_ok();
            let kept = if unread || read(path).is_err() {
                Some(private_file::set_aside(path)?)
            } else {
                None
            };
            self.unread.store(false, Ordering::Relaxed);
            private_file::write(path, &serde_json::to_string_pretty(settings)?)?;
            Ok(kept.map(|kept| kept.display().to_string()))
        };
        save().map_err(|e| ConfigError::Write(format!("{e:#}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config_file::FileConfigStore;
    use crate::testing::TempDir;
    use datadam_core::domain::{
        AppConfig, SettingsProblem, ThemeChoice, UpdateSettings, ViewSettings,
    };
    use datadam_core::ports::ConfigStore;

    #[test]
    fn settings_round_trip_in_a_private_file() {
        let dir = TempDir::new();
        let path = dir.path().join("config").join("settings.json");
        let store = FileSettingsStore::at(Some(path.clone()));
        let settings = Settings {
            updates: UpdateSettings {
                check_updates: false,
                auto_update: true,
            },
            view: ViewSettings {
                theme: ThemeChoice::Dark,
                mono_grid: true,
                animations: false,
            },
        };
        store.save(&settings).unwrap();
        store.save(&settings).unwrap();
        assert_eq!(store.load().settings, settings);
        assert!(!path.with_extension("json.tmp").exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    #[test]
    fn a_missing_or_empty_file_gives_the_defaults() {
        let dir = TempDir::new();
        let path = dir.path().join("settings.json");
        let store = FileSettingsStore::at(Some(path.clone()));
        assert_eq!(store.load(), FoundSettings::default());
        std::fs::write(&path, " \n").unwrap();
        assert_eq!(store.load(), FoundSettings::default());
        assert_eq!(store.save(&Settings::default()), Ok(None));
        assert_eq!(kept(&dir), [""; 0]);
    }

    /// The files beside the settings, with what is in them.
    fn kept(dir: &TempDir) -> Vec<String> {
        let files = std::fs::read_dir(dir.path()).unwrap();
        let mut files: Vec<_> = files.map(|f| f.unwrap().path()).collect();
        files.retain(|f| f.file_name().unwrap() != "settings.json");
        files.sort();
        let text = |f: &PathBuf| String::from_utf8_lossy(&std::fs::read(f).unwrap()).into_owned();
        files.iter().map(text).collect()
    }

    fn dark() -> Settings {
        let mut settings = Settings::default();
        settings.view.theme = ThemeChoice::Dark;
        settings
    }

    #[test]
    fn a_wrong_value_costs_only_that_value() {
        let dir = TempDir::new();
        let path = dir.path().join("settings.json");
        let text = r#"{"check_updates":false,"auto_update":true,"theme":"dark",
            "mono_grid":"yes","animations":null,"language":["nl"]}"#;
        std::fs::write(&path, text).unwrap();
        let store = FileSettingsStore::at(Some(path));
        let FoundSettings { settings, problem } = store.load();
        assert!(settings.updates.auto_update && !settings.updates.check_updates);
        assert_eq!(settings.view, dark().view);
        let names = ["animations", "mono_grid"].map(String::from).to_vec();
        assert_eq!(problem, Some(SettingsProblem::Values(names)));
        // After a choice, the file is right.
        assert_eq!(store.save(&settings), Ok(None));
        let problem = None;
        assert_eq!(store.load(), FoundSettings { settings, problem });
    }

    #[test]
    fn a_file_that_could_not_be_read_is_kept() {
        for text in [r#"{"auto_update":true,"che"#, "[true]", "null"] {
            let dir = TempDir::new();
            let path = dir.path().join("settings.json");
            std::fs::write(&path, text).unwrap();
            let store = FileSettingsStore::at(Some(path.clone()));
            let FoundSettings { settings, problem } = store.load();
            assert_eq!(settings, Settings::default());
            let Some(SettingsProblem::Unreadable(why)) = problem else {
                panic!("{problem:?}");
            };
            assert!(why.contains("settings.json"), "{why}");
            assert_eq!(std::fs::read_to_string(&path).unwrap(), text);

            let place = store.save(&dark()).unwrap().expect("where it is");
            assert_eq!(std::fs::read_to_string(place).unwrap(), text);
            assert_eq!(store.load().settings, dark());
            // Only once.
            assert_eq!(store.save(&Settings::default()), Ok(None));
            assert_eq!(kept(&dir), [text]);
        }
    }

    /// The defaults are in use then, and they are not what the user wrote.
    #[test]
    fn a_file_that_was_repaired_in_the_meantime_is_kept_too() {
        let dir = TempDir::new();
        let path = dir.path().join("settings.json");
        std::fs::write(&path, "{ broken").unwrap();
        let store = FileSettingsStore::at(Some(path.clone()));
        store.load();
        let repaired = r#"{"auto_update":true}"#;
        std::fs::write(&path, repaired).unwrap();
        assert!(store.save(&dark()).unwrap().is_some());
        assert_eq!(kept(&dir), [repaired]);
    }

    #[cfg(unix)]
    #[test]
    fn a_file_that_may_not_be_read_is_kept() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TempDir::new();
        let path = dir.path().join("settings.json");
        std::fs::write(&path, "mine").unwrap();
        std::fs::set_permissions(&path, PermissionsExt::from_mode(0o000)).unwrap();
        let store = FileSettingsStore::at(Some(path));
        assert!(store.load().problem.is_some());
        let place = store.save(&dark()).unwrap().expect("where it is");
        std::fs::set_permissions(place, PermissionsExt::from_mode(0o600)).unwrap();
        assert_eq!(kept(&dir), ["mine"]);
    }

    #[cfg(unix)]
    #[test]
    fn a_file_that_can_not_be_kept_stays_as_it_is() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TempDir::new();
        let path = dir.path().join("settings.json");
        std::fs::write(&path, "{ broken").unwrap();
        // Writing the temporary file would work.
        std::fs::write(path.with_extension("json.tmp"), "").unwrap();
        let mode = |mode| {
            std::fs::set_permissions(dir.path(), PermissionsExt::from_mode(mode)).unwrap();
        };
        let store = FileSettingsStore::at(Some(path.clone()));
        store.load();
        mode(0o500);
        let saved = store.save(&dark());
        mode(0o700);
        assert!(matches!(saved, Err(ConfigError::Write(_))), "{saved:?}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{ broken");
        // The next choice tries again.
        assert!(store.save(&dark()).unwrap().is_some());
    }

    #[test]
    fn a_file_of_another_version_keeps_what_is_known() {
        let dir = TempDir::new();
        let path = dir.path().join("settings.json");
        std::fs::write(&path, r#"{"auto_update":true,"language":"nl"}"#).unwrap();
        let FoundSettings { settings, problem } = FileSettingsStore::at(Some(path)).load();
        assert_eq!(problem, None);
        assert!(settings.updates.auto_update && settings.updates.check_updates);
    }

    #[test]
    fn without_a_location_nothing_is_saved() {
        let store = FileSettingsStore::at(None);
        assert_eq!(store.load(), FoundSettings::default());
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
