//! The files that exports are written to, wherever the user chose.

use std::fs::{File, Permissions};
use std::io::{BufWriter, ErrorKind, Write};
use std::path::{Path, PathBuf};

use datadam_core::error::ExportError;
use datadam_core::ports::{ExportFile, ExportFiles};

pub struct DiskExports;

impl ExportFiles for DiskExports {
    fn create(&self, path: &Path) -> Result<Box<dyn ExportFile>, ExportError> {
        let failed = |e| failed(path, e);
        let target = through_links(path);
        // Renaming would also replace a file that may not be written.
        let old = match File::options().write(true).open(&target) {
            Ok(old) => Some(old.metadata().map_err(failed)?.permissions()),
            Err(e) if e.kind() == ErrorKind::NotFound => None,
            Err(e) => return Err(failed(e)),
        };
        let (part, file) = create_part(&target).map_err(failed)?;
        let part = PartFile {
            path: path.to_path_buf(),
            target,
            part,
            file: Some(BufWriter::new(file)),
        };
        if let Some(old) = old {
            part.set_permissions(old).map_err(failed)?;
        }
        Ok(Box::new(part))
    }
}

/// The file that a link leads to, which does not have to be there yet; `path`
/// itself when it is no link.
fn through_links(path: &Path) -> PathBuf {
    /// As many as Linux follows.
    const MOST: usize = 40;
    let mut path = path.to_path_buf();
    for _ in 0..MOST {
        let Ok(to) = std::fs::read_link(&path) else {
            break;
        };
        path = path.parent().unwrap_or(Path::new("")).join(to);
    }
    path
}

/// A new file next to `target`. Another export to the same file can be busy, so
/// one that is there already is left alone.
fn create_part(target: &Path) -> std::io::Result<(PathBuf, File)> {
    const TRIES: usize = 100;
    let mut n = 1;
    loop {
        let mut name = target.file_name().unwrap_or_default().to_os_string();
        name.push(match n {
            1 => ".part".to_owned(),
            n => format!(".{n}.part"),
        });
        let part = target.with_file_name(name);
        match File::create_new(&part) {
            Ok(file) => return Ok((part, file)),
            Err(e) if e.kind() == ErrorKind::AlreadyExists && n < TRIES => n += 1,
            Err(e) => return Err(e),
        }
    }
}

fn failed(path: &Path, e: std::io::Error) -> ExportError {
    ExportError(format!("{}: {e}", path.display()))
}

/// Next to the file it is for, and renamed to it when it is whole.
struct PartFile {
    /// As the user chose it, for the errors.
    path: PathBuf,
    /// Where that leads to.
    target: PathBuf,
    part: PathBuf,
    /// `None` once it is finished.
    file: Option<BufWriter<File>>,
}

impl PartFile {
    /// Only when they differ: not every disk lets you change them.
    fn set_permissions(&self, wanted: Permissions) -> std::io::Result<()> {
        match &self.file {
            Some(file) if file.get_ref().metadata()?.permissions() != wanted => {
                file.get_ref().set_permissions(wanted)
            }
            _ => Ok(()),
        }
    }
}

impl ExportFile for PartFile {
    fn write(&mut self, text: &str) -> Result<(), ExportError> {
        let Some(file) = &mut self.file else {
            return Ok(());
        };
        let written = file.write_all(text.as_bytes());
        written.map_err(|e| failed(&self.path, e))
    }

    fn finish(mut self: Box<Self>) -> Result<(), ExportError> {
        let Some(file) = &mut self.file else {
            return Ok(());
        };
        file.flush().map_err(|e| failed(&self.path, e))?;
        std::fs::rename(&self.part, &self.target).map_err(|e| failed(&self.path, e))?;
        self.file = None;
        Ok(())
    }
}

impl Drop for PartFile {
    fn drop(&mut self) {
        if self.file.take().is_some() {
            let _ = std::fs::remove_file(&self.part);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TempDir;

    #[test]
    fn a_file_gets_its_name_only_when_it_is_whole() {
        let folder = std::env::temp_dir().join(format!("datadam-export-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("t.csv");
        std::fs::write(&path, "old").unwrap();
        let there = || std::fs::read_to_string(&path).unwrap();

        let mut file = DiskExports.create(&path).unwrap();
        file.write("half").unwrap();
        drop(file);
        assert_eq!(there(), "old");
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 1);

        let mut file = DiskExports.create(&path).unwrap();
        file.write("a").unwrap();
        file.write("b").unwrap();
        assert_eq!(there(), "old");
        file.finish().unwrap();
        assert_eq!(there(), "ab");
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 1);

        assert!(DiskExports.create(&folder.join("no/t.csv")).is_err());
        std::fs::remove_dir_all(&folder).unwrap();
    }

    fn export(path: &Path, text: &str) -> Result<(), ExportError> {
        let mut file = DiskExports.create(path)?;
        file.write(text)?;
        file.finish()
    }

    fn names(folder: &Path) -> Vec<String> {
        let entries = std::fs::read_dir(folder).unwrap();
        let mut names: Vec<_> = entries
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    #[cfg(unix)]
    #[test]
    fn an_export_goes_through_a_link() {
        use std::os::unix::fs::symlink;
        let dir = TempDir::new();
        let (links, files) = (dir.path().join("links"), dir.path().join("files"));
        std::fs::create_dir(&links).unwrap();
        std::fs::create_dir(&files).unwrap();
        std::fs::write(files.join("old.csv"), "old").unwrap();
        symlink("../files/old.csv", links.join("old.csv")).unwrap();
        // To another link, and that one to a file that is not there yet.
        symlink("again.csv", links.join("new.csv")).unwrap();
        symlink(files.join("new.csv"), links.join("again.csv")).unwrap();
        for name in ["old.csv", "new.csv"] {
            export(&links.join(name), name).unwrap();
            let link = std::fs::symlink_metadata(links.join(name)).unwrap();
            assert!(link.is_symlink(), "{name}");
            let text = std::fs::read_to_string(files.join(name)).unwrap();
            assert_eq!(text, name);
        }
        assert_eq!(names(&links), ["again.csv", "new.csv", "old.csv"]);
        assert_eq!(names(&files), ["new.csv", "old.csv"]);
    }

    #[cfg(unix)]
    #[test]
    fn an_export_keeps_the_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TempDir::new();
        let path = dir.path().join("t.csv");
        let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        for expect in [0o600, 0o640] {
            std::fs::write(&path, "old").unwrap();
            std::fs::set_permissions(&path, PermissionsExt::from_mode(expect)).unwrap();
            let mut file = DiskExports.create(&path).unwrap();
            // Others may not look at it while it is written either.
            assert_eq!(mode(&dir.path().join("t.csv.part")), expect);
            file.write("new").unwrap();
            file.finish().unwrap();
            assert_eq!(mode(&path), expect);
            assert_eq!(std::fs::read_to_string(&path).unwrap(), "new");
        }
    }

    #[test]
    fn a_failed_export_leaves_nothing() {
        let dir = TempDir::new();
        let path = dir.path().join("t.csv");
        std::fs::create_dir(&path).unwrap();
        assert!(export(&path, "text").is_err(), "a folder has that name");
        assert_eq!(names(dir.path()), ["t.csv"]);
        // The same when that is only found out at the end.
        std::fs::remove_dir(&path).unwrap();
        let file = DiskExports.create(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        assert!(file.finish().is_err());
        assert_eq!(names(dir.path()), ["t.csv"]);
    }

    /// Otherwise the one that is done first gives its name to a file that the
    /// other still writes to.
    #[test]
    fn two_exports_to_one_file_do_not_mix() {
        let dir = TempDir::new();
        let path = dir.path().join("t.csv");
        let mut first = DiskExports.create(&path).unwrap();
        let mut second = DiskExports.create(&path).unwrap();
        first.write("first").unwrap();
        second.write("2").unwrap();
        first.finish().unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "first");
        second.finish().unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "2");
        assert_eq!(names(dir.path()), ["t.csv"]);
    }

    #[cfg(unix)]
    #[test]
    fn a_file_that_may_not_be_written_stays() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TempDir::new();
        let path = dir.path().join("t.csv");
        std::fs::write(&path, "old").unwrap();
        std::fs::set_permissions(&path, PermissionsExt::from_mode(0o400)).unwrap();
        if std::fs::File::options().write(true).open(&path).is_ok() {
            return; // Root may write to everything.
        }
        assert!(export(&path, "new").is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "old");
        assert_eq!(names(dir.path()), ["t.csv"]);
    }
}
