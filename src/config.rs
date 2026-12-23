//! Saved connections as JSON in the OS config directory. Passwords are not
//! in it: they live in the OS keychain (see [`crate::secrets`]).

use std::path::PathBuf;

use anyhow::{Context, Result};

pub use crate::domain::connection::*;

impl AppConfig {
    pub fn path() -> Option<PathBuf> {
        directories::ProjectDirs::from("dev", "datadam", "datadam")
            .map(|d| d.config_dir().join("connections.json"))
    }

    pub fn load() -> Self {
        let Some(path) = Self::path() else {
            return Self::default();
        };
        match std::fs::read_to_string(&path) {
            Ok(text) => serde_json::from_str(&text).unwrap_or_else(|e| {
                eprintln!("Could not read {}: {e}", path.display());
                Self::default()
            }),
            Err(_) => Self::default(),
        }
    }

    pub fn save(&self) -> Result<()> {
        let path = Self::path().context("No config directory found")?;
        self.save_to(&path)
    }

    /// Writes the config atomically: a temporary file that is readable by the
    /// owner only from the start, renamed over the old one.
    pub fn save_to(&self, path: &std::path::Path) -> Result<()> {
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
        file.write_all(serde_json::to_string_pretty(self)?.as_bytes())?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&tmp, path)
            .with_context(|| format!("Writing to {} failed", path.display()))?;
        Ok(())
    }
}

/// Creates the config directory, readable by the owner only (on Unix).
fn create_private_dir(dir: &std::path::Path) -> Result<()> {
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
    use crate::domain::new_id;

    #[cfg(unix)]
    #[test]
    fn config_file_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("datadam-cfg-{}", new_id()));
        let path = dir.join("connections.json");
        AppConfig::default().save_to(&path).unwrap();
        AppConfig::default().save_to(&path).unwrap();
        let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&path), 0o600);
        assert_eq!(mode(&dir), 0o700);
        assert!(!path.with_extension("json.tmp").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
