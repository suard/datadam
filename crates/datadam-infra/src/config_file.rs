//! Saved connections as JSON in the OS config directory. Passwords are not
//! in it: they live in the OS keychain (see [`crate::keychain`]), or on macOS
//! encrypted in a file of their own (see [`crate::password_store`]).

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};

use datadam_core::domain::AppConfig;
use datadam_core::error::ConfigError;
use datadam_core::ports::ConfigStore;

use crate::private_file;

/// The saved connections as a JSON file.
pub struct FileConfigStore {
    path: Option<PathBuf>,
}

impl FileConfigStore {
    /// `connections.json` in the OS config directory.
    pub fn system() -> Self {
        Self::at(private_file::in_config_dir("connections.json"))
    }

    /// A store at `path`; with `None` nothing is read or saved.
    pub fn at(path: Option<PathBuf>) -> Self {
        Self { path }
    }
}

impl ConfigStore for FileConfigStore {
    fn load(&self) -> AppConfig {
        match &self.path {
            Some(path) => private_file::read_or_default(path),
            None => AppConfig::default(),
        }
    }

    fn save(&self, cfg: &AppConfig) -> Result<(), ConfigError> {
        let path = self.path.as_ref().ok_or(ConfigError::NoLocation)?;
        let save = || -> Result<()> {
            set_aside_unreadable(path)?;
            private_file::write(path, &serde_json::to_string_pretty(cfg)?)
        };
        save().map_err(|e| ConfigError::Write(format!("{e:#}")))
    }

    fn location(&self) -> Option<String> {
        self.path.as_ref().map(|p| p.display().to_string())
    }
}

/// Renames a file that this version cannot read, so a save does not destroy
/// the connections in it: it may be damaged, or written by a newer Datadam.
fn set_aside_unreadable(path: &Path) -> Result<()> {
    // The same read as `load`, so the two never disagree.
    if private_file::read::<AppConfig>(path).is_ok() {
        return Ok(());
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    // A rename replaces what is there: take the first second that is free.
    let aside = (now..)
        .map(|seconds| path.with_file_name(format!("connections-unreadable-{seconds}.json")))
        .find(|aside| aside.symlink_metadata().is_err())
        .context("No free name for the unreadable file")?;
    std::fs::rename(path, &aside).with_context(|| {
        format!(
            "{} is unreadable and could not be renamed to {}",
            path.display(),
            aside.display()
        )
    })?;
    eprintln!(
        "Kept the unreadable {} as {}",
        path.display(),
        aside.display()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TempDir;
    use datadam_core::domain::{ConnectionConfig, DriverKind, new_id};

    /// The files that were set aside, with their content.
    fn set_aside(dir: &TempDir) -> Vec<Vec<u8>> {
        let mut found: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| {
                let name = path.file_name().unwrap().to_str().unwrap();
                name.strip_prefix("connections-unreadable-")
                    .and_then(|rest| rest.strip_suffix(".json"))
                    .is_some_and(|seconds| seconds.parse::<u64>().is_ok())
            })
            .collect();
        found.sort();
        found.iter().map(|p| std::fs::read(p).unwrap()).collect()
    }

    fn one_connection() -> AppConfig {
        let mut cfg = AppConfig::default();
        cfg.upsert(ConnectionConfig::new(DriverKind::MySql));
        cfg
    }

    #[test]
    fn a_file_that_cannot_be_read_survives_a_save() {
        let unknown_driver = br#"{"connections":[{"id":1,"name":"x","driver":"Oracle",
            "host":"h","port":1,"user":"u"}]}"#;
        // JSON but for one byte, in a field that is not ours.
        let not_utf8 = b"{\"connections\":[{\"id\":7,\"name\":\"Shop\",\"driver\":\"Postgres\",\
            \"host\":\"h\",\"port\":1,\"user\":\"u\",\"note\":\"caf\xE9\"}]}";
        for content in [&unknown_driver[..], not_utf8, b"{ broken", b"\xff\xfe", b""] {
            let dir = TempDir::new();
            let path = dir.path().join("connections.json");
            std::fs::write(&path, content).unwrap();
            let store = FileConfigStore::at(Some(path));
            assert_eq!(store.load().connections.len(), 0);
            store.save(&one_connection()).unwrap();
            assert_eq!(store.load().connections.len(), 1);
            // The next save is a normal one.
            store.save(&one_connection()).unwrap();
            assert_eq!(set_aside(&dir), [content]);
        }
    }

    #[test]
    fn a_second_unreadable_file_does_not_replace_the_first() {
        let dir = TempDir::new();
        let path = dir.path().join("connections.json");
        let store = FileConfigStore::at(Some(path.clone()));
        for content in ["first", "second", "third"] {
            std::fs::write(&path, content).unwrap();
            store.save(&one_connection()).unwrap();
        }
        assert_eq!(set_aside(&dir), [&b"first"[..], b"second", b"third"]);
    }

    #[cfg(unix)]
    #[test]
    fn a_file_that_cannot_be_set_aside_stops_the_save() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TempDir::new();
        let path = dir.path().join("connections.json");
        std::fs::write(&path, "{ broken").unwrap();
        // Writing the temporary file still works: only the rename can fail.
        std::fs::write(path.with_extension("json.tmp"), "").unwrap();
        let mode = |mode| {
            std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(mode)).unwrap();
        };
        mode(0o500);
        let saved = FileConfigStore::at(Some(path.clone())).save(&one_connection());
        mode(0o700);
        assert!(
            matches!(&saved, Err(ConfigError::Write(e)) if e.contains("unreadable")),
            "{saved:?}"
        );
        assert_eq!(std::fs::read(&path).unwrap(), b"{ broken");
    }

    #[cfg(unix)]
    #[test]
    fn a_file_that_may_not_be_opened_survives_a_save() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TempDir::new();
        let path = dir.path().join("connections.json");
        std::fs::write(&path, "secret list").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();
        let store = FileConfigStore::at(Some(path));
        store.save(&one_connection()).unwrap();
        assert_eq!(store.load().connections.len(), 1);
        for entry in std::fs::read_dir(dir.path()).unwrap() {
            let readable = std::fs::Permissions::from_mode(0o600);
            std::fs::set_permissions(entry.unwrap().path(), readable).unwrap();
        }
        assert_eq!(set_aside(&dir), [b"secret list"]);
    }

    #[test]
    fn a_normal_save_sets_nothing_aside() {
        let dir = TempDir::new();
        let store = FileConfigStore::at(Some(dir.path().join("connections.json")));
        store.save(&one_connection()).unwrap();
        store.save(&AppConfig::default()).unwrap();
        assert!(set_aside(&dir).is_empty());
        assert_eq!(store.load().connections.len(), 0);
    }

    #[test]
    fn the_file_keeps_its_format() {
        let dir = TempDir::new();
        let path = dir.path().join("connections.json");
        // As version 0.1.0 writes it.
        let text = r#"{
  "connections": [
    {
      "id": 7,
      "name": "Shop",
      "driver": "Postgres",
      "host": "localhost",
      "port": 5432,
      "user": "postgres",
      "save_password": true,
      "database": null,
      "use_tls": false,
      "tls_accept_invalid_certs": false,
      "mode": "read_only"
    }
  ]
}"#;
        std::fs::write(&path, text).unwrap();
        let store = FileConfigStore::at(Some(path.clone()));
        store.save(&store.load()).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
    }

    #[cfg(unix)]
    #[test]
    fn config_file_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("datadam-cfg-{}", new_id()));
        let path = dir.join("connections.json");
        let store = FileConfigStore::at(Some(path.clone()));
        store.save(&AppConfig::default()).unwrap();
        store.save(&AppConfig::default()).unwrap();
        assert_eq!(store.load().connections.len(), 0);
        let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&path), 0o600);
        assert_eq!(mode(&dir), 0o700);
        assert!(!path.with_extension("json.tmp").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
