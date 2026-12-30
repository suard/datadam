//! The files that exports are written to, wherever the user chose.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};

use datadam_core::error::ExportError;
use datadam_core::ports::{ExportFile, ExportFiles};

pub struct DiskExports;

impl ExportFiles for DiskExports {
    fn create(&self, path: &Path) -> Result<Box<dyn ExportFile>, ExportError> {
        let mut name = path.file_name().unwrap_or_default().to_os_string();
        name.push(".part");
        let part = path.with_file_name(name);
        let file = File::create(&part).map_err(|e| failed(path, e))?;
        Ok(Box::new(PartFile {
            path: path.to_path_buf(),
            part,
            file: Some(BufWriter::new(file)),
        }))
    }
}

fn failed(path: &Path, e: std::io::Error) -> ExportError {
    ExportError(format!("{}: {e}", path.display()))
}

/// Next to the file it is for, and renamed to it when it is whole.
struct PartFile {
    path: PathBuf,
    part: PathBuf,
    /// `None` once it is finished.
    file: Option<BufWriter<File>>,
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
}
