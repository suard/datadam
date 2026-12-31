//! The files that exports are written to, wherever the user chose. One whose
//! name ends in `.gz` is compressed.

use std::fs::File;
use std::io::{BufWriter, ErrorKind, Result as IoResult, Write};
use std::path::{Path, PathBuf};

use datadam_core::error::ExportError;
use datadam_core::ports::{ExportFile, ExportFiles};
use flate2::Compression;
use flate2::write::GzEncoder;

pub struct DiskExports;

impl ExportFiles for DiskExports {
    fn create(&self, path: &Path) -> Result<Box<dyn ExportFile>, ExportError> {
        let failed = |e| failed(path, e);
        let target = behind_links(path).map_err(failed)?;
        let old = std::fs::metadata(&target).ok().map(|old| old.permissions());
        let (part, file) = create_part(&target, old.is_some()).map_err(failed)?;
        Ok(Box::new(PartFile {
            path: target,
            part,
            #[cfg(unix)]
            old,
            file: Some(Writer::new(file, is_gz(path))),
        }))
    }
}

/// Whether the name asks for a compressed file. The name decides, and not the
/// dialog, because the user can still change it when saving: what is in a file
/// is then always what its name says.
fn is_gz(path: &Path) -> bool {
    path.extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("gz"))
}

enum Writer {
    Plain(BufWriter<File>),
    Gz(GzEncoder<BufWriter<File>>),
}

impl Writer {
    fn new(file: File, gz: bool) -> Self {
        let file = BufWriter::new(file);
        if gz {
            Self::Gz(GzEncoder::new(file, Compression::default()))
        } else {
            Self::Plain(file)
        }
    }

    fn write_all(&mut self, bytes: &[u8]) -> IoResult<()> {
        match self {
            Self::Plain(file) => file.write_all(bytes),
            Self::Gz(file) => file.write_all(bytes),
        }
    }

    /// Writes what is still in memory, and the end of a compressed file.
    fn end(&mut self) -> IoResult<&File> {
        let file = match self {
            Self::Plain(file) => file,
            Self::Gz(file) => {
                file.try_finish()?;
                file.get_mut()
            }
        };
        file.flush()?;
        Ok(file.get_ref())
    }
}

/// The file that `path` leads to, which does not have to be there yet. A link
/// itself is never replaced.
fn behind_links(path: &Path) -> IoResult<PathBuf> {
    let mut path = path.to_path_buf();
    // As many as Linux follows.
    for _ in 0..40 {
        if !path.is_symlink() {
            return Ok(path);
        }
        let to = std::fs::read_link(&path)?;
        path = path.parent().unwrap_or(Path::new("")).join(to);
    }
    Err(std::io::Error::other("too many links"))
}

/// A new file next to `target`, which only the user can read when it is to be
/// `private`. Never one that is there already.
fn create_part(target: &Path, private: bool) -> IoResult<(PathBuf, File)> {
    let mut options = File::options();
    options.write(true).create_new(true);
    #[cfg(unix)]
    if private {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    #[cfg(not(unix))]
    let _ = private;
    let mut number = 0;
    loop {
        let mut name = target.file_name().unwrap_or_default().to_os_string();
        name.push(match number {
            0 => ".part".to_string(),
            n => format!(".part{n}"),
        });
        let part = target.with_file_name(name);
        match options.open(&part) {
            Err(e) if e.kind() == ErrorKind::AlreadyExists && number < 1_000 => number += 1,
            file => return Ok((part, file?)),
        }
    }
}

fn failed(path: &Path, e: std::io::Error) -> ExportError {
    ExportError(format!("{}: {e}", path.display()))
}

/// Next to the file it is for, and renamed to it when it is whole.
struct PartFile {
    path: PathBuf,
    part: PathBuf,
    /// Of the file that it replaces.
    #[cfg(unix)]
    old: Option<std::fs::Permissions>,
    /// `None` once it is finished.
    file: Option<Writer>,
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
        let file = file.end().map_err(|e| failed(&self.path, e))?;
        #[cfg(not(unix))]
        let _ = file;
        // On Windows this is only whether it is read-only, which would be in the
        // way of the new name.
        #[cfg(unix)]
        if let Some(old) = self.old.take() {
            let set = file.set_permissions(old);
            set.map_err(|e| failed(&self.path, e))?;
        }
        std::fs::rename(&self.part, &self.path).map_err(|e| failed(&self.path, e))?;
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

    /// A folder of its own for a test.
    fn folder(name: &str) -> PathBuf {
        let name = format!("datadam-export-{name}-{}", std::process::id());
        let folder = std::env::temp_dir().join(name);
        std::fs::create_dir_all(&folder).unwrap();
        folder
    }

    fn save(path: &Path, text: &str) {
        let mut file = DiskExports.create(path).unwrap();
        file.write(text).unwrap();
        file.finish().unwrap();
    }

    fn read(path: &Path) -> String {
        std::fs::read_to_string(path).unwrap()
    }

    fn count(folder: &Path) -> usize {
        std::fs::read_dir(folder).unwrap().count()
    }

    #[test]
    fn a_name_that_ends_in_gz_gives_a_compressed_file() {
        use std::io::Read;
        let folder = folder("gz");
        let text = "id,name\n1,Ada é\n".repeat(10_000);
        for name in ["t.csv.gz", "T.CSV.GZ"] {
            let path = folder.join(name);
            save(&path, &text);
            let packed = std::fs::read(&path).unwrap();
            assert!(packed.len() < text.len() / 10, "{}", packed.len());
            let mut back = String::new();
            let mut unpack = flate2::read::GzDecoder::new(&packed[..]);
            unpack.read_to_string(&mut back).unwrap();
            assert!(back == text);
            std::fs::remove_file(&path).unwrap();
        }
        save(&folder.join("gz"), "plain");
        assert_eq!(read(&folder.join("gz")), "plain");

        // Stopped halfway, the file that was there is still what it was.
        let path = folder.join("old.csv.gz");
        std::fs::write(&path, "old").unwrap();
        let mut file = DiskExports.create(&path).unwrap();
        file.write(&text).unwrap();
        drop(file);
        assert_eq!((read(&path), count(&folder)), ("old".into(), 2));
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_file_of_the_user_is_not_written_over() {
        let folder = folder("own");
        let (path, own) = (folder.join("t.csv"), folder.join("t.csv.part"));
        std::fs::write(&own, "mine").unwrap();
        save(&path, "a");
        drop(DiskExports.create(&path).unwrap());
        assert_eq!((read(&own), read(&path)), ("mine".into(), "a".into()));

        // Two at once do not write in each other's file.
        let mut first = DiskExports.create(&path).unwrap();
        let mut second = DiskExports.create(&path).unwrap();
        first.write("first").unwrap();
        second.write("second").unwrap();
        first.finish().unwrap();
        assert_eq!(read(&path), "first");
        second.finish().unwrap();
        assert_eq!((read(&own), read(&path)), ("mine".into(), "second".into()));
        assert_eq!(count(&folder), 2);
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_file_that_can_not_get_its_name_leaves_nothing_behind() {
        let folder = folder("name");
        let path = folder.join("t.csv");
        std::fs::create_dir_all(path.join("full")).unwrap();
        let file = DiskExports.create(&path);
        assert!(file.and_then(|file| file.finish()).is_err());
        assert_eq!(count(&folder), 1);
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_replaced_file_keeps_its_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let folder = folder("mode");
        let mode = |path: &Path| path.metadata().unwrap().permissions().mode() & 0o777;
        let usual = folder.join("usual");
        std::fs::write(&usual, "").unwrap();
        let usual = mode(&usual);
        let path = folder.join("t.csv");
        save(&path, "new");
        assert_eq!(mode(&path), usual);
        for wanted in [0o600, 0o640, 0o664] {
            std::fs::set_permissions(&path, PermissionsExt::from_mode(wanted)).unwrap();
            let mut file = DiskExports.create(&path).unwrap();
            file.write("secret").unwrap();
            for entry in std::fs::read_dir(&folder).unwrap() {
                let entry = entry.unwrap().path();
                if entry.to_string_lossy().contains(".part") {
                    assert_eq!(mode(&entry), 0o600, "nobody else reads it halfway");
                }
            }
            file.finish().unwrap();
            assert_eq!((mode(&path), read(&path)), (wanted, "secret".into()));
        }
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_link_stays_and_the_file_behind_it_is_replaced() {
        use std::os::unix::fs::symlink;
        let folder = folder("link");
        let (here, there) = (folder.join("here"), folder.join("there"));
        std::fs::create_dir_all(&here).unwrap();
        std::fs::create_dir_all(&there).unwrap();
        let (link, second) = (here.join("t.csv"), here.join("second.csv"));
        symlink("../there/real.csv", &link).unwrap();
        symlink("t.csv", &second).unwrap();
        // At first there is no file behind it.
        for text in ["a", "b"] {
            save(&second, text);
            assert!(link.is_symlink() && second.is_symlink());
            assert_eq!(read(&there.join("real.csv")), text);
            assert_eq!((count(&here), count(&there)), (2, 1));
        }
        let round = here.join("round");
        symlink("round", &round).unwrap();
        assert!(DiskExports.create(&round).is_err());
        assert!(round.is_symlink());
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
