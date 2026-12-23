//! Saved connections as JSON in the OS config directory. Passwords are not
//! in it: they live in the OS keychain (see [`crate::secrets`]).

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

pub use datadam_core::domain::connection::*;
use datadam_core::error::ConfigError;
use datadam_core::ports::ConfigStore;

/// The saved connections as a JSON file.
pub struct FileConfigStore {
    path: Option<PathBuf>,
}

impl FileConfigStore {
    /// `connections.json` in the OS config directory.
    pub fn system() -> Self {
        Self::at(
            directories::ProjectDirs::from("dev", "datadam", "datadam")
                .map(|d| d.config_dir().join("connections.json")),
        )
    }

    /// A store at `path`; with `None` nothing is read or saved.
    pub fn at(path: Option<PathBuf>) -> Self {
        Self { path }
    }
}

impl ConfigStore for FileConfigStore {
    fn load(&self) -> AppConfig {
        let Some(path) = &self.path else {
            return AppConfig::default();
        };
        match std::fs::read_to_string(path) {
            Ok(text) => serde_json::from_str(&text).unwrap_or_else(|e| {
                eprintln!("Could not read {}: {e}", path.display());
                AppConfig::default()
            }),
            Err(_) => AppConfig::default(),
        }
    }

    fn save(&self, cfg: &AppConfig) -> Result<(), ConfigError> {
        let path = self.path.as_ref().ok_or(ConfigError::NoLocation)?;
        save_to(cfg, path).map_err(|e| ConfigError::Write(format!("{e:#}")))
    }

    fn location(&self) -> Option<String> {
        self.path.as_ref().map(|p| p.display().to_string())
    }
}

/// Writes the config atomically: a temporary file that is readable by the
/// owner only from the start, renamed over the old one.
fn save_to(cfg: &AppConfig, path: &Path) -> Result<()> {
    use std::io::Write;

    if let Some(dir) = path.parent() {
        create_private_dir(dir)?;
    }
    let tmp = path.with_extension("json.tmp");
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options
        .open(&tmp)
        .with_context(|| format!("Writing to {} failed", tmp.display()))?;
    file.write_all(serde_json::to_string_pretty(cfg)?.as_bytes())?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(&tmp, path).with_context(|| format!("Writing to {} failed", path.display()))?;
    Ok(())
}

/// Creates the config directory, readable by the owner only (on Unix).
fn create_private_dir(dir: &Path) -> Result<()> {
    if dir.exists() {
        return Ok(());
    }
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder
        .create(dir)
        .with_context(|| format!("Creating {} failed", dir.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use datadam_core::domain::new_id;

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
