//! Files in the config directory that only their owner may read.

use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use serde::de::DeserializeOwned;

/// `name` in the OS config directory.
pub(crate) fn in_config_dir(name: &str) -> Option<PathBuf> {
    directories::ProjectDirs::from("dev", "datadam", "datadam").map(|d| d.config_dir().join(name))
}

/// Reads a JSON file; `None` when there is none.
pub(crate) fn read<T: DeserializeOwned>(path: &Path) -> Result<Option<T>> {
    let text = match std::fs::read_to_string(path) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        text => text?,
    };
    Ok(Some(serde_json::from_str(&text)?))
}

/// Like [`read`], with the default when there is no file or it can't be read.
pub(crate) fn read_or_default<T: DeserializeOwned + Default>(path: &Path) -> T {
    let found = read(path).unwrap_or_else(|e| {
        eprintln!("Could not read {}: {e:#}", path.display());
        None
    });
    found.unwrap_or_default()
}

/// Writes a JSON file atomically: a temporary file that is readable by the
/// owner only from the start, renamed over the old one. After an `Ok` it is on
/// the disk.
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
    // Only then does the new name survive a power cut.
    #[cfg(unix)]
    if let Some(dir) = path.parent() {
        std::fs::File::open(dir)
            .and_then(|dir| dir.sync_all())
            .with_context(|| format!("Writing to {} failed", dir.display()))?;
    }
    Ok(())
}

/// Renames a file that could not be read, so that a save does not destroy what
/// is in it: it may be damaged, or written by a newer Datadam. Returns its new
/// name, such as `connections-unreadable-1798665710.json`.
pub(crate) fn set_aside(path: &Path) -> Result<PathBuf> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let name = path.file_stem().unwrap_or_default().to_string_lossy();
    // A rename replaces what is there: take the first second that is free.
    let aside = (now..)
        .map(|seconds| path.with_file_name(format!("{name}-unreadable-{seconds}.json")))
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
    Ok(aside)
}

/// Creates the config directory, readable by the owner only (on Unix).
pub(crate) fn create_private_dir(dir: &Path) -> Result<()> {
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
