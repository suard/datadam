//! Files in the config directory that only their owner may read.

use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

/// `name` in the OS config directory.
pub(crate) fn in_config_dir(name: &str) -> Option<PathBuf> {
    directories::ProjectDirs::from("dev", "datadam", "datadam").map(|d| d.config_dir().join(name))
}

/// Writes a JSON file atomically: a temporary file that is readable by the
/// owner only from the start, renamed over the old one.
pub(crate) fn write(path: &Path, text: &str) -> Result<()> {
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
    file.write_all(text.as_bytes())?;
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
