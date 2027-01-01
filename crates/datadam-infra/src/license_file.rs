//! The file with the licenses of all software in the app. `datadam-release`
//! puts it there.

use std::path::{Path, PathBuf};
use std::process::Command;

use datadam_core::error::OpenError;
use datadam_core::ports::LicenseFile;

/// Where the file is, in `Contents` of the app.
pub const PLACE: &str = "Resources/Licenses.txt";

/// The file of the app that runs.
pub struct BundledLicenses {
    /// `None` when there is none: in a Datadam that someone built.
    file: Option<PathBuf>,
}

impl BundledLicenses {
    /// May block: it looks on disk.
    pub fn system() -> Self {
        let program = std::env::current_exe().and_then(|path| path.canonicalize());
        Self {
            file: program.ok().and_then(|program| file_of(&program)),
        }
    }
}

/// The file of the app that has `program`, when it is there.
fn file_of(program: &Path) -> Option<PathBuf> {
    let contents = program.parent()?.parent()?;
    let file = contents.join(PLACE);
    (contents.ends_with("Contents") && file.is_file()).then_some(file)
}

/// What opens `file` in the program for text. Without `-t` that could be a
/// program for developers, which takes long to start.
fn opening(file: &Path) -> Command {
    let mut open = Command::new("/usr/bin/open");
    open.arg("-t").arg(file);
    open
}

impl LicenseFile for BundledLicenses {
    fn is_there(&self) -> bool {
        self.file.is_some()
    }

    fn open(&self) -> Result<(), OpenError> {
        let file = self.file.as_deref();
        let file =
            file.ok_or_else(|| OpenError("This Datadam has no file with licenses".into()))?;
        let output = opening(file).output();
        let output = output.map_err(|e| OpenError(format!("Starting open failed: {e}")))?;
        if output.status.success() {
            return Ok(());
        }
        let said = String::from_utf8_lossy(&output.stderr);
        Err(OpenError(said.trim().to_owned()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TempDir;

    #[test]
    fn only_an_app_with_the_file_has_licenses() {
        let dir = TempDir::new();
        let contents = dir.path().join("Datadam.app/Contents");
        let program = contents.join("MacOS/datadam");
        std::fs::create_dir_all(contents.join("Resources")).unwrap();
        assert_eq!(file_of(&program), None);
        std::fs::write(contents.join(PLACE), "MIT").unwrap();
        assert_eq!(file_of(&program), Some(contents.join(PLACE)));

        // As cargo builds it, next to a folder with that name.
        let target = dir.path().join("target");
        std::fs::create_dir_all(target.join("Resources")).unwrap();
        std::fs::write(target.join(PLACE), "MIT").unwrap();
        assert_eq!(file_of(&target.join("debug/datadam")), None);
        assert!(!BundledLicenses::system().is_there());
    }

    #[test]
    fn it_opens_in_the_program_for_text() {
        let open = opening(Path::new("/A b/Licenses.txt"));
        assert_eq!(open.get_program(), "/usr/bin/open");
        let args: Vec<_> = open.get_args().collect();
        assert_eq!(args, ["-t", "/A b/Licenses.txt"]);
    }

    /// Opens no window: there is nothing to open.
    #[test]
    fn a_file_that_is_gone_is_an_error() {
        let dir = TempDir::new();
        for file in [None, Some(dir.path().join("gone.txt"))] {
            let error = BundledLicenses { file }.open().unwrap_err();
            assert!(!error.to_string().is_empty());
        }
    }
}
