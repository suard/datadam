//! Replaces the running `Datadam.app` on macOS, behind [`Installer`].
//!
//! Everything happens in a hidden folder beside the app, because an app can
//! only be swapped in one step within a volume:
//!
//! ```text
//! .datadam-update/lock                   held while one Datadam is updating
//! .datadam-update/work/                  the download and its unpacking
//! .datadam-update/ready/Datadam.app      complete and checked: the staged version
//! .datadam-update/previous/Datadam.app   the old version, after the swap
//! ```
//!
//! That folder may be in a place where other users can make files too, such as
//! `/Users/Shared`. So it is only used when it is this user's own: otherwise
//! someone else could plant an app in it, or have files elsewhere deleted.

use std::ffi::{CString, OsStr};
use std::fs::{DirBuilder, File, OpenOptions, TryLockError};
use std::io::{Error, ErrorKind};
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::{DirBuilderExt as _, MetadataExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::thread::ThreadId;

use datadam_core::domain::update::{Blocked, Release, Version};
use datadam_core::error::UpdateError;
use datadam_core::ports::Installer;

const IDENTIFIER: &str = "dev.datadam.datadam";
const APP: &str = "Datadam.app";

pub struct MacInstaller {
    bundle: Option<PathBuf>,
    /// The version of this process, which can be older than the app on disk.
    running: Option<Version>,
    held: Mutex<Option<Held>>,
}

/// The update lock, and the thread that took it. One update runs on one
/// thread, so its own clean-up can be told from another one in this process.
struct Held {
    lock: File,
    thread: ThreadId,
}

impl MacInstaller {
    /// For the app that is running now.
    pub fn system() -> Self {
        let program = std::env::current_exe().and_then(|path| path.canonicalize());
        Self::at(program.ok().and_then(|path| bundle_of(&path)))
    }

    /// For the app at `bundle`; `None` when Datadam does not run from one.
    pub fn at(bundle: Option<PathBuf>) -> Self {
        Self {
            bundle,
            running: env!("CARGO_PKG_VERSION").parse().ok(),
            held: Mutex::default(),
        }
    }

    fn places(&self) -> Result<Places<'_>, UpdateError> {
        let blocked = || failed(Blocked::NotBundled.to_string());
        let bundle = self.bundle.as_deref().ok_or_else(blocked)?;
        let root = bundle.parent().ok_or_else(blocked)?.join(".datadam-update");
        Ok(Places {
            bundle,
            root,
            running: self.running,
        })
    }

    fn held(&self) -> MutexGuard<'_, Option<Held>> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Takes the update lock, unless this thread has it already.
    fn take_lock(&self, places: &Places) -> Result<(), UpdateError> {
        let thread = std::thread::current().id();
        match &*self.held() {
            Some(held) if held.thread != thread => return Err(UpdateError::Busy),
            Some(held) if own_folder(&places.root)? && places.is_lock(&held.lock) => {
                return Ok(());
            }
            _ => {}
        }
        // Someone may have removed the folder during the update. The lock is
        // then worth nothing: another Datadam can have made the folder anew.
        if self.has_lock() {
            self.free_lock();
        }
        let lock = places.lock()?;
        *self.held() = Some(Held { lock, thread });
        Ok(())
    }

    /// Whether this thread took the lock and still has it.
    fn has_lock(&self) -> bool {
        let thread = std::thread::current().id();
        self.held().as_ref().is_some_and(|h| h.thread == thread)
    }

    fn free_lock(&self) {
        if let Some(held) = self.held().take() {
            // Closing the file is not enough: a program that another thread is
            // starting right now can share it for a moment.
            let _ = held.lock.unlock();
        }
    }
}

struct Places<'a> {
    bundle: &'a Path,
    root: PathBuf,
    running: Option<Version>,
}

impl Places<'_> {
    fn work(&self) -> PathBuf {
        self.root.join("work")
    }

    fn ready(&self) -> PathBuf {
        self.root.join("ready")
    }

    fn previous(&self) -> PathBuf {
        self.root.join("previous")
    }

    /// Whether `previous` holds the last version that worked, now that
    /// `on_disk` is in place: nobody has started that one yet, or it is
    /// damaged. Its own first start cleans up.
    fn keeps_previous(&self, on_disk: Option<Version>) -> bool {
        self.previous().join(APP).exists() && (on_disk.is_none() || on_disk > self.running)
    }

    /// Removes what an update made before it was staged. Needs the lock.
    fn abandon(&self) {
        let _ = remove(&self.work());
        // Only when it is empty: staging can fail just before the last step.
        let _ = std::fs::remove_dir(self.ready());
        if !self.ready().exists() && !self.previous().exists() {
            self.remove_root();
        }
    }

    /// Removes the lock, and the folder when nothing else is in it.
    fn remove_root(&self) {
        let _ = std::fs::remove_file(self.root.join("lock"));
        let _ = std::fs::remove_dir(&self.root);
    }

    /// Whether `file` is still the lock file in the folder.
    fn is_lock(&self, file: &File) -> bool {
        let now = self.root.join("lock").symlink_metadata();
        match (now, file.metadata()) {
            (Ok(now), Ok(file)) => (now.dev(), now.ino()) == (file.dev(), file.ino()),
            _ => false,
        }
    }

    fn lock(&self) -> Result<File, UpdateError> {
        let path = self.root.join("lock");
        let failure = |e: Error| disk_error("Locking", &path, &e);
        // Another Datadam that cleans up removes the file. A lock on a file
        // that is gone keeps nobody out, so then it starts again.
        for _ in 0..100 {
            make_private_dir(&self.root)?;
            if !own_folder(&self.root)? {
                continue;
            }
            let opened = OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(false)
                .mode(0o600)
                .custom_flags(libc::O_NOFOLLOW)
                .open(&path);
            let file = match opened {
                Ok(file) => file,
                // Both can mean that the folder was removed just now.
                Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::InvalidInput) => {
                    continue;
                }
                Err(e) => return Err(failure(e)),
            };
            match file.try_lock() {
                Ok(()) => {}
                Err(TryLockError::WouldBlock) => return Err(UpdateError::Busy),
                Err(TryLockError::Error(e)) => return Err(failure(e)),
            }
            if self.is_lock(&file) {
                return Ok(file);
            }
        }
        Err(UpdateError::Busy)
    }

    fn stage(&self, release: &Release) -> Result<(), UpdateError> {
        let zip = self.work().join(&release.file);
        if !zip.is_file() {
            return Err(failed("The download is gone"));
        }
        let unpacked = self.work().join("unpacked");
        run(Command::new("/usr/bin/ditto")
            .args(["-x", "-k"])
            .arg(zip)
            .arg(&unpacked))?;
        let app = only_app(&unpacked)?;
        let version = check(&app)?;
        if version != release.version {
            return Err(untrusted(format!(
                "The app is version {version}, not {}",
                release.version
            )));
        }
        // The rename below may reach the disk before the files do.
        sync(&app)?;

        let ready = self.ready();
        remove(&ready)?;
        make_dir(&ready)?;
        rename(&app, &ready.join(APP))?;
        // Only saves space.
        let _ = remove(&self.work());
        Ok(())
    }

    fn install(&self) -> Result<Version, UpdateError> {
        let staged = self.ready().join(APP);
        if !staged.exists() {
            return Err(failed("There is no update ready to install"));
        }
        let version = check(&staged)?;
        // After a crash, or an update by hand, this can be the old version.
        let current = version_of(self.bundle);
        refuse_not_newer(version, current)?;
        swap(&staged, self.bundle)?;
        // From here on the new version is in place, so nothing fails any more.
        // The old one is kept, to put back when the new one does not start.
        // Unless an even older one is still there: then the version that was
        // just replaced never started, and that older one is the last that did.
        let previous = self.previous();
        if self.keeps_previous(current) {
            let _ = remove(&self.ready());
        } else {
            let _ = remove(&previous)
                .and_then(|()| make_dir(&previous))
                .and_then(|()| rename(&staged, &previous.join(APP)));
        }
        Ok(version)
    }
}

impl Installer for MacInstaller {
    fn ready(&self) -> Result<(), Blocked> {
        let bundle = self.bundle.as_deref().ok_or(Blocked::NotBundled)?;
        let parent = bundle.parent().ok_or(Blocked::NotBundled)?;
        if bundle
            .components()
            .any(|part| part.as_os_str() == "AppTranslocation")
        {
            return Err(Blocked::Translocated);
        }
        if !writable(bundle) || !writable(parent) {
            return Err(Blocked::NotWritable(parent.display().to_string()));
        }
        Ok(())
    }

    fn begin(&self, release: &Release) -> Result<PathBuf, UpdateError> {
        // The file name becomes a part of the path.
        release.check()?;
        self.ready()
            .map_err(|blocked| failed(blocked.to_string()))?;
        let places = self.places()?;
        refuse_not_newer(release.version, version_of(places.bundle))?;
        self.take_lock(&places)?;
        if let Err(e) = remove(&places.work()).and_then(|()| make_dir(&places.work())) {
            places.abandon();
            self.free_lock();
            return Err(e);
        }
        Ok(places.work().join(&release.file))
    }

    fn stage(&self, release: &Release) -> Result<(), UpdateError> {
        let places = self.places()?;
        self.take_lock(&places)?;
        // After a failure `clean_up` still needs the lock, and frees it.
        places.stage(release)?;
        self.free_lock();
        Ok(())
    }

    fn staged(&self) -> Option<Version> {
        let places = self.places().ok()?;
        match own_folder(&places.root) {
            Ok(true) => version_of(&places.ready().join(APP)),
            _ => None,
        }
    }

    fn install(&self) -> Result<Version, UpdateError> {
        let places = self.places()?;
        // Without this, looking for an update that is not there would make
        // the folder.
        if !own_folder(&places.root)? {
            return Err(failed("There is no update ready to install"));
        }
        self.take_lock(&places)?;
        let result = places.install();
        self.free_lock();
        result
    }

    fn relaunch(&self) -> Result<(), UpdateError> {
        let mut open = Command::new("/usr/bin/open");
        open.arg("-n");
        // macOS starts apps with the user's own home folder, also when this
        // Datadam was given another one.
        if let Some(home) = std::env::var_os("HOME") {
            let mut value = std::ffi::OsString::from("HOME=");
            value.push(home);
            open.arg("--env").arg(value);
        }
        run(open.arg(self.places()?.bundle))
    }

    fn clean_up(&self) {
        let Ok(places) = self.places() else {
            return;
        };
        // This thread still has the lock, so its update failed before it was
        // staged. What is staged was there before, maybe by another Datadam.
        if self.has_lock() {
            let ours = own_folder(&places.root) == Ok(true)
                && self
                    .held()
                    .as_ref()
                    .is_some_and(|h| places.is_lock(&h.lock));
            if ours {
                places.abandon();
            }
            self.free_lock();
            return;
        }
        if own_folder(&places.root) != Ok(true) || self.take_lock(&places).is_err() {
            return;
        }
        // What cannot be removed now is removed the next time.
        let _ = remove(&places.work());
        let _ = remove(&places.ready());
        if !places.keeps_previous(version_of(places.bundle)) {
            let _ = remove(&places.previous());
        }
        places.remove_root();
        self.free_lock();
    }
}

/// The app that `program` is in: `X.app/Contents/MacOS/program`.
fn bundle_of(program: &Path) -> Option<PathBuf> {
    let macos = program.parent()?;
    let contents = macos.parent()?;
    let app = contents.parent()?;
    let is_app = macos.ends_with("MacOS")
        && contents.ends_with("Contents")
        && app.extension().is_some_and(|e| e == "app");
    is_app.then(|| app.into())
}

/// `current` is on disk, and `None` when that app is damaged.
fn refuse_not_newer(version: Version, current: Option<Version>) -> Result<(), UpdateError> {
    match current {
        Some(current) if version <= current => Err(UpdateError::AlreadyInstalled(current)),
        _ => Ok(()),
    }
}

fn untrusted(what: impl Into<String>) -> UpdateError {
    UpdateError::Untrusted(what.into())
}

fn failed(what: impl Into<String>) -> UpdateError {
    UpdateError::Install(what.into())
}

fn disk_error(doing: &str, path: &Path, error: &Error) -> UpdateError {
    match error.kind() {
        ErrorKind::StorageFull | ErrorKind::QuotaExceeded => UpdateError::DiskFull,
        ErrorKind::PermissionDenied => failed(format!(
            "Datadam may not change what is in {}",
            path.parent().unwrap_or(path).display()
        )),
        _ => failed(format!("{doing} {} failed: {error}", path.display())),
    }
}

/// Everything was writable, so this is macOS guarding the app itself.
fn not_allowed() -> UpdateError {
    failed(
        "macOS did not allow Datadam to change itself. You can allow it in System Settings > \
         Privacy & Security > App Management",
    )
}

fn make_dir(path: &Path) -> Result<(), UpdateError> {
    match std::fs::create_dir(path) {
        Err(e) if e.kind() != ErrorKind::AlreadyExists => Err(disk_error("Creating", path, &e)),
        _ => Ok(()),
    }
}

/// Makes a folder that only this user can use.
fn make_private_dir(path: &Path) -> Result<(), UpdateError> {
    match DirBuilder::new().mode(0o700).create(path) {
        Err(e) if e.kind() != ErrorKind::AlreadyExists => Err(disk_error("Creating", path, &e)),
        _ => Ok(()),
    }
}

/// Whether `path` is there. It must then be a real folder, not a link, that
/// belongs to this user and that nobody else can write to.
fn own_folder(path: &Path) -> Result<bool, UpdateError> {
    let found = match path.symlink_metadata() {
        Ok(found) => found,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(disk_error("Reading", path, &e)),
    };
    // SAFETY: takes nothing and cannot fail.
    let me = unsafe { libc::geteuid() };
    if found.is_dir() && found.uid() == me && found.mode() & 0o022 == 0 {
        return Ok(true);
    }
    Err(failed(format!(
        "{} is a link, or others can change it, so Datadam does not use it. Remove it and try again",
        path.display()
    )))
}

fn remove(path: &Path) -> Result<(), UpdateError> {
    match std::fs::remove_dir_all(path) {
        Err(e) if e.kind() != ErrorKind::NotFound => Err(disk_error("Removing", path, &e)),
        _ => Ok(()),
    }
}

fn rename(from: &Path, to: &Path) -> Result<(), UpdateError> {
    std::fs::rename(from, to).map_err(|e| disk_error("Moving", from, &e))
}

/// Exchanges two apps in one step: at every moment there is a whole one.
fn swap(one: &Path, other: &Path) -> Result<(), UpdateError> {
    let (from, to) = (c_path(one)?, c_path(other)?);
    // SAFETY: both are valid C strings that live until after the call.
    let result = unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_SWAP) };
    if result == 0 {
        return Ok(());
    }
    let error = Error::last_os_error();
    Err(match error.raw_os_error() {
        Some(libc::ENOTSUP | libc::EINVAL) => {
            failed("The disk that Datadam is on cannot replace an app in one step")
        }
        Some(libc::EPERM | libc::EACCES) => {
            let closed = [one, other]
                .into_iter()
                .find(|path| !path.parent().is_some_and(writable));
            match closed {
                Some(path) => disk_error("Replacing", path, &error),
                None => not_allowed(),
            }
        }
        _ => disk_error("Replacing", other, &error),
    })
}

fn writable(path: &Path) -> bool {
    allows(path, libc::W_OK)
}

fn allows(path: &Path, mode: libc::c_int) -> bool {
    // SAFETY: a valid C string that lives until after the call.
    c_path(path).is_ok_and(|path| unsafe { libc::access(path.as_ptr(), mode) } == 0)
}

fn c_path(path: &Path) -> Result<CString, UpdateError> {
    CString::new(path.as_os_str().as_bytes()).map_err(|_| failed("A path with a NUL character"))
}

/// Waits until everything in `path` is on the disk.
fn sync(path: &Path) -> Result<(), UpdateError> {
    let failure = |e: Error| disk_error("Writing", path, &e);
    let kind = path.symlink_metadata().map_err(failure)?.file_type();
    if kind.is_dir() {
        for entry in std::fs::read_dir(path).map_err(failure)? {
            sync(&entry.map_err(failure)?.path())?;
        }
    } else if kind.is_file() {
        File::open(path)
            .and_then(|file| file.sync_all())
            .map_err(failure)?;
    }
    Ok(())
}

/// The one thing in `dir`, which must be an app.
fn only_app(dir: &Path) -> Result<PathBuf, UpdateError> {
    let failure = |e: Error| disk_error("Reading", dir, &e);
    let entries: Vec<_> = std::fs::read_dir(dir)
        .and_then(Iterator::collect)
        .map_err(failure)?;
    if let [entry] = &entries[..]
        && entry.path().extension() == Some(OsStr::new("app"))
        && entry.file_type().map_err(failure)?.is_dir()
    {
        return Ok(entry.path());
    }
    Err(untrusted("The download does not hold exactly one app"))
}

/// Whether this is Datadam, whole and unchanged, and can start on this Mac.
/// Gives its version.
fn check(app: &Path) -> Result<Version, UpdateError> {
    let identifier = info(app, "CFBundleIdentifier");
    if identifier.as_deref() != Some(IDENTIFIER) {
        return Err(untrusted(format!("The app is not Datadam: {identifier:?}")));
    }
    let version = version_of(app).ok_or_else(|| untrusted("The app has no version"))?;
    run(Command::new("/usr/bin/codesign")
        .args(["--verify", "--strict"])
        .arg(app))
    .map_err(|e| untrusted(format!("The app was changed: {e}")))?;
    can_start(app, version)?;
    Ok(version)
}

/// Without this, an update could replace a working app with one that macOS
/// refuses to open.
fn can_start(app: &Path, version: Version) -> Result<(), UpdateError> {
    if let Some(needed) = info(app, "LSMinimumSystemVersion") {
        let system = output(Command::new("/usr/bin/sw_vers").arg("-productVersion"))
            .ok_or_else(|| failed("The version of macOS is unknown"))?;
        if !runs_on(&needed, &system) {
            return Err(failed(format!(
                "Datadam {version} needs macOS {needed} or newer, and this is macOS {system}"
            )));
        }
    }
    let program = info(app, "CFBundleExecutable")
        .map(|name| app.join("Contents/MacOS").join(name))
        .filter(|program| program.is_file() && allows(program, libc::X_OK));
    match program {
        Some(_) => Ok(()),
        None => Err(failed(format!("Datadam {version} cannot be started"))),
    }
}

/// Whether macOS `system` is at least `needed`. A part that is missing is 0;
/// a text that is not a version is never enough.
fn runs_on(needed: &str, system: &str) -> bool {
    let parts = |text: &str| -> Option<Vec<u64>> {
        let mut parts: Vec<u64> = text
            .split('.')
            .map(|part| part.parse().ok())
            .collect::<Option<_>>()?;
        parts.resize(parts.len().max(3), 0);
        Some(parts)
    };
    match (parts(needed), parts(system)) {
        (Some(needed), Some(system)) => system >= needed,
        _ => false,
    }
}

fn version_of(app: &Path) -> Option<Version> {
    info(app, "CFBundleShortVersionString")?.parse().ok()
}

/// A text from the app's `Info.plist`.
fn info(app: &Path, key: &str) -> Option<String> {
    let plist = app.join("Contents/Info.plist");
    if !plist.exists() {
        return None;
    }
    let args = ["-extract", key, "raw", "-o", "-"];
    output(Command::new("/usr/bin/plutil").args(args).arg(plist))
}

/// What a tool of macOS answers, or `None` when it fails.
fn output(command: &mut Command) -> Option<String> {
    let output = command.output().ok()?;
    let text = String::from_utf8(output.stdout).ok()?;
    output.status.success().then(|| text.trim_end().into())
}

/// Runs a tool of macOS, and fails with what it said.
fn run(command: &mut Command) -> Result<(), UpdateError> {
    let program = command.get_program().to_string_lossy().into_owned();
    let output = command
        .output()
        .map_err(|e| failed(format!("Starting {program} failed: {e}")))?;
    if output.status.success() {
        return Ok(());
    }
    let said = String::from_utf8_lossy(&output.stderr);
    if said.contains("No space left on device") {
        return Err(UpdateError::DiskFull);
    }
    Err(failed(format!("{program} failed: {}", said.trim())))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::OnceLock;

    use datadam_core::domain::update::Progress;
    use datadam_core::ports::ReleaseSource;
    use datadam_core::usecase::update::prepare;

    use super::*;
    use crate::releases::GitHubReleases;
    use crate::testing::{Answer, Server, TempDir, release, sealed, throwaway_key};

    const ID: &str = "dev.datadam.datadam";
    const LATEST: &str = "/latest/download/datadam-macos-arm64.update";
    const ZIP: &str = "/download/v0.2.0/Datadam-0.2.0-macos-arm64.zip";

    fn system(program: &str, args: &[&Path]) {
        let output = Command::new(program).args(args).output().unwrap();
        assert!(output.status.success(), "{program} {args:?}: {output:?}");
    }

    /// A program that notes in its `HOME` that it was started, and ends.
    fn program() -> &'static [u8] {
        static PROGRAM: OnceLock<Vec<u8>> = OnceLock::new();
        PROGRAM.get_or_init(|| {
            let dir = TempDir::new();
            let source = dir.path().join("app.c");
            let code = r#"
                #include <stdio.h>
                #include <stdlib.h>
                int main(int n, char **args) {
                    char path[2000];
                    snprintf(path, sizeof path, "%s/started", getenv("HOME"));
                    FILE *f = fopen(path, "w");
                    if (f) { fputs(args[0], f); fclose(f); }
                    return 0;
                }"#;
            std::fs::write(&source, code).unwrap();
            let built = dir.path().join("app");
            system("/usr/bin/cc", &[&source, Path::new("-o"), &built]);
            std::fs::read(built).unwrap()
        })
    }

    /// Makes a signed `Datadam.app` in `dir`.
    fn app(dir: &Path, id: &str, version: &str) -> PathBuf {
        app_with(dir, id, version, "13.0", 0o755)
    }

    /// The same, for this macOS and with this mode of the program.
    fn app_with(dir: &Path, id: &str, version: &str, system_version: &str, mode: u32) -> PathBuf {
        let app = dir.join("Datadam.app");
        let contents = app.join("Contents");
        std::fs::create_dir_all(contents.join("MacOS")).unwrap();
        std::fs::create_dir_all(contents.join("Resources")).unwrap();
        std::fs::write(contents.join("Resources/note"), version).unwrap();
        let licenses = contents.join(crate::license_file::PLACE);
        std::fs::write(&licenses, "MIT").unwrap();
        std::fs::set_permissions(&licenses, PermissionsExt::from_mode(0o444)).unwrap();
        let plist = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?><plist version="1.0"><dict>
            <key>CFBundleIdentifier</key><string>{id}</string>
            <key>CFBundleExecutable</key><string>datadam</string>
            <key>CFBundlePackageType</key><string>APPL</string>
            <key>CFBundleShortVersionString</key><string>{version}</string>
            <key>LSMinimumSystemVersion</key><string>{system_version}</string>
            </dict></plist>"#
        );
        std::fs::write(contents.join("Info.plist"), plist).unwrap();
        let binary = contents.join("MacOS/datadam");
        std::fs::write(&binary, program()).unwrap();
        std::fs::set_permissions(&binary, PermissionsExt::from_mode(mode)).unwrap();
        let args = ["--force", "--sign", "-"].map(Path::new);
        system("/usr/bin/codesign", &[&args[..], &[&app]].concat());
        app
    }

    /// Zips what is in `dir`.
    fn zip(dir: &Path) -> Vec<u8> {
        let out = TempDir::new();
        let zip = out.path().join("zip");
        let args = ["-c", "-k", "--norsrc", "--noextattr"].map(Path::new);
        system("/usr/bin/ditto", &[&args[..], &[dir, &zip]].concat());
        std::fs::read(zip).unwrap()
    }

    /// The zip of a release with only this app.
    fn app_zip(id: &str, version: &str) -> Vec<u8> {
        let dir = TempDir::new();
        app(dir.path(), id, version);
        zip(dir.path())
    }

    /// Everything in a folder: path to mode and content.
    fn snapshot(dir: &Path) -> BTreeMap<PathBuf, (u32, Vec<u8>)> {
        let mut found = BTreeMap::new();
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let mode = path.symlink_metadata().unwrap().permissions().mode();
            if path.is_dir() {
                found.extend(snapshot(&path));
                found.insert(path, (mode, vec![]));
            } else {
                let content = std::fs::read(&path).unwrap();
                found.insert(path, (mode, content));
            }
        }
        found
    }

    /// A folder with version 0.1.0 of the app.
    struct Setup {
        dir: TempDir,
        bundle: PathBuf,
        installer: MacInstaller,
    }

    /// The installer of a Datadam of this version, started from `bundle`.
    fn running(version: &str, bundle: &Path) -> MacInstaller {
        MacInstaller {
            running: version.parse().ok(),
            ..MacInstaller::at(Some(bundle.into()))
        }
    }

    fn setup() -> Setup {
        let dir = TempDir::new();
        let bundle = app(dir.path(), ID, "0.1.0");
        let installer = running("0.1.0", &bundle);
        Setup {
            dir,
            bundle,
            installer,
        }
    }

    impl Setup {
        fn root(&self) -> PathBuf {
            self.dir.path().join(".datadam-update")
        }

        /// Makes the folder of the updater, whatever the umask is, with
        /// `inner` in it.
        fn make_root(&self, inner: &str) {
            std::fs::create_dir_all(self.root().join(inner)).unwrap();
            std::fs::set_permissions(self.root(), PermissionsExt::from_mode(0o755)).unwrap();
        }

        /// Downloads and stages without a server.
        fn stage(&self, version: &str) -> Result<(), UpdateError> {
            let zip = app_zip(ID, version);
            let release = release(version, &zip);
            let to = self.installer.begin(&release)?;
            std::fs::write(to, zip).unwrap();
            self.installer.stage(&release)
        }
    }

    fn shown(bundle: &Path) -> String {
        std::fs::read_to_string(bundle.join("Contents/Resources/note")).unwrap()
    }

    /// The whole path, with the steps in the order of the core.
    fn update(source: &GitHubReleases, installer: &MacInstaller) -> Result<Version, UpdateError> {
        let current = "0.1.0".parse().unwrap();
        let release = source.latest()?;
        prepare(source, installer, current, &release, &Progress::default())?;
        installer.install()
    }

    #[test]
    fn a_release_is_downloaded_checked_and_swapped_in() {
        let s = setup();
        let (key, public) = throwaway_key();
        let server = Server::start();
        let zip = app_zip(ID, "0.2.0");
        server.answer(LATEST, Answer::Body(sealed(&release("0.2.0", &zip), &key)));
        server.answer(ZIP, Answer::Body(zip));
        let source = GitHubReleases::at(server.base.clone(), vec![public]);

        assert_eq!(s.installer.ready(), Ok(()));
        assert_eq!(s.installer.staged(), None);
        assert_eq!(update(&source, &s.installer), Ok("0.2.0".parse().unwrap()));
        assert_eq!(shown(&s.bundle), "0.2.0");
        assert_eq!(shown(&s.root().join("previous/Datadam.app")), "0.1.0");
        assert_eq!(s.installer.staged(), None);
        let file = s.bundle.join("Contents").join(crate::license_file::PLACE);
        let mode = file.metadata().unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o444, "the licenses stay read-only");
        // No quarantine: macOS would ask about every update.
        let marks = Command::new("/usr/bin/xattr")
            .arg("-r")
            .arg(&s.bundle)
            .output()
            .unwrap();
        let marks = String::from_utf8(marks.stdout).unwrap();
        assert!(!marks.contains("quarantine"), "{marks}");

        // The old version stays until the new one has started.
        s.installer.clean_up();
        assert_eq!(shown(&s.root().join("previous/Datadam.app")), "0.1.0");
        running("0.2.0", &s.bundle).clean_up();
        assert!(!s.root().exists());
        assert_eq!(shown(&s.bundle), "0.2.0");
    }

    /// Tries to update with this zip and these answers, and checks that the
    /// app stays exactly as it was.
    fn fails(
        what: &str,
        zip: &[u8],
        latest: Option<Answer>,
        download: Option<Answer>,
    ) -> UpdateError {
        let s = setup();
        let (key, public) = throwaway_key();
        let server = Server::start();
        let described = Answer::Body(sealed(&release("0.2.0", zip), &key));
        server.answer(LATEST, latest.unwrap_or(described));
        server.answer(ZIP, download.unwrap_or(Answer::Body(zip.to_vec())));
        let source = GitHubReleases::with_short_waits(server.base.clone(), vec![public]);
        let before = snapshot(s.dir.path());
        let Err(error) = update(&source, &s.installer) else {
            panic!("{what} was installed");
        };
        // Also: nothing else is left in the folder.
        assert!(snapshot(s.dir.path()) == before, "{what}: {error:?}");
        error
    }

    #[test]
    fn a_failed_download_leaves_the_app_as_it_was() {
        let zip = app_zip(ID, "0.2.0");
        let (other_key, _) = throwaway_key();
        let foreign = sealed(&release("0.2.0", &zip), &other_key);
        let longer = [&zip[..], b"x"].concat();
        let shorter = zip[..zip.len() - 1].to_vec();
        let mut changed = zip.clone();
        changed[zip.len() / 2] ^= 1;
        let elsewhere = || Answer::Redirect("http://192.0.2.1/x".into());

        let untrusted = |e: &UpdateError| matches!(e, UpdateError::Untrusted(_));
        let server = |e: &UpdateError| matches!(e, UpdateError::Server(_));
        let unreachable = |e: &UpdateError| matches!(e, UpdateError::Unreachable(_));
        type Case<'a> = (
            &'a str,
            Option<Answer>,
            Option<Answer>,
            &'a dyn Fn(&UpdateError) -> bool,
        );
        let cases: [Case; 11] = [
            (
                "wrongly signed",
                Some(Answer::Body(foreign)),
                None,
                &untrusted,
            ),
            ("no release", Some(Answer::Status(404)), None, &|e| {
                *e == UpdateError::NoRelease
            }),
            ("latest 500", Some(Answer::Status(500)), None, &server),
            ("latest elsewhere", Some(elsewhere()), None, &server),
            ("too long", None, Some(Answer::Body(longer)), &untrusted),
            ("too short", None, Some(Answer::Body(shorter)), &untrusted),
            ("wrong hash", None, Some(Answer::Body(changed)), &untrusted),
            ("zip 404", None, Some(Answer::Status(404)), &server),
            ("zip 500", None, Some(Answer::Status(500)), &server),
            ("zip elsewhere", None, Some(elsewhere()), &server),
            (
                "stalls",
                None,
                Some(Answer::Stall(zip[..100].to_vec())),
                &unreachable,
            ),
        ];
        for (what, latest, download, expected) in cases {
            let error = fails(what, &zip, latest, download);
            assert!(expected(&error), "{what}: {error:?}");
        }
    }

    #[test]
    fn a_wrong_app_in_a_signed_zip_leaves_the_app_as_it_was() {
        let changed = |change: &dyn Fn(&Path)| {
            let dir = TempDir::new();
            app(dir.path(), ID, "0.2.0");
            change(dir.path());
            zip(dir.path())
        };
        for (what, zip) in [
            ("another version", app_zip(ID, "0.3.0")),
            ("another program", app_zip("com.example.other", "0.2.0")),
            (
                "a changed file",
                changed(&|dir| {
                    let file = dir.join("Datadam.app/Contents/Resources/note");
                    std::fs::write(file, "changed").unwrap();
                }),
            ),
            (
                "two apps",
                changed(&|dir| {
                    std::fs::create_dir(dir.join("Other.app")).unwrap();
                }),
            ),
            (
                "no app",
                changed(&|dir| {
                    std::fs::rename(dir.join("Datadam.app"), dir.join("Datadam")).unwrap();
                }),
            ),
            (
                "a link to an app",
                changed(&|dir| {
                    std::fs::rename(dir.join("Datadam.app"), dir.join(".hidden")).unwrap();
                    std::os::unix::fs::symlink("/Applications", dir.join("Datadam.app")).unwrap();
                }),
            ),
        ] {
            let error = fails(what, &zip, None, None);
            assert!(
                matches!(error, UpdateError::Untrusted(_)),
                "{what}: {error:?}"
            );
        }
        let error = fails("not a zip", b"not a zip", None, None);
        assert!(matches!(error, UpdateError::Install(_)), "{error:?}");
    }

    #[test]
    fn cancelling_leaves_the_app_as_it_was() {
        let s = setup();
        let before = snapshot(s.dir.path());
        let server = Server::start();
        server.answer(ZIP, Answer::Stall(b"1".to_vec()));
        let source = GitHubReleases::at(server.base.clone(), vec![]);
        let release = release("0.2.0", b"12345");
        let to = s.installer.begin(&release).unwrap();
        let progress = Progress::default();
        progress.cancel();
        assert_eq!(
            source.fetch(&release, &to, &progress),
            Err(UpdateError::Cancelled)
        );
        s.installer.clean_up();
        assert!(snapshot(s.dir.path()) == before);
    }

    #[test]
    fn the_bundle_is_found_from_the_program_in_it() {
        let found = |path: &str| bundle_of(Path::new(path));
        assert_eq!(
            found("/Applications/Datadam.app/Contents/MacOS/datadam"),
            Some("/Applications/Datadam.app".into())
        );
        assert_eq!(found("/src/target/debug/datadam"), None);
        assert_eq!(found("/src/Contents/MacOS/datadam"), None);
        assert_eq!(found("/Applications/Datadam.app/datadam"), None);
        assert_eq!(MacInstaller::at(None).ready(), Err(Blocked::NotBundled));
    }

    #[test]
    fn an_app_in_the_wrong_place_is_not_ready_and_stays_untouched() {
        let s = setup();
        let moved = s.dir.path().join("AppTranslocation/x/d");
        std::fs::create_dir_all(&moved).unwrap();
        let moved = app(&moved, ID, "0.1.0");
        let before = snapshot(s.dir.path());
        assert_eq!(
            MacInstaller::at(Some(moved)).ready(),
            Err(Blocked::Translocated)
        );

        let read_only = |path: &Path| {
            let usual = path.metadata().unwrap().permissions();
            std::fs::set_permissions(path, PermissionsExt::from_mode(0o555)).unwrap();
            let ready = s.installer.ready();
            let begun = s.installer.begin(&release("0.2.0", b"x"));
            std::fs::set_permissions(path, usual).unwrap();
            assert!(begun.is_err());
            ready
        };
        let parent = s.dir.path().display().to_string();
        let blocked = Err(Blocked::NotWritable(parent));
        assert_eq!(read_only(s.dir.path()), blocked);
        assert_eq!(read_only(&s.bundle), blocked);
        assert_eq!(s.installer.ready(), Ok(()));
        assert!(snapshot(s.dir.path()) == before);
    }

    #[test]
    fn a_second_datadam_waits_its_turn() {
        let s = setup();
        let other = MacInstaller::at(Some(s.bundle.clone()));
        let new = release("0.2.0", b"x");
        s.stage("0.2.0").unwrap();
        let to = s.installer.begin(&new).unwrap();
        std::fs::write(&to, "half").unwrap();

        assert_eq!(other.begin(&new), Err(UpdateError::Busy));
        assert_eq!(other.install(), Err(UpdateError::Busy));
        other.clean_up();
        assert_eq!(std::fs::read(&to).unwrap(), b"half", "not removed");
        assert_eq!(shown(&s.bundle), "0.1.0");

        // The clean-up of a failed update leaves what was staged before it.
        s.installer.clean_up();
        assert!(!s.root().join("work").exists());
        assert_eq!(s.installer.staged(), Some(new.version));
        assert!(other.begin(&new).is_ok());
    }

    #[test]
    fn a_failed_update_leaves_what_another_datadam_staged() {
        let s = setup();
        s.stage("0.2.0").unwrap();
        let server = Server::start();
        let source = GitHubReleases::at(server.base.clone(), vec![]);
        let other = running("0.1.0", &s.bundle);
        let current = "0.1.0".parse().unwrap();
        let attempt = |release: &Release, progress: &Progress| {
            prepare(&source, &other, current, release, progress).unwrap_err()
        };
        // The download is missing, is not a zip, and is cancelled.
        let missing = attempt(&release("0.2.0", b"x"), &Progress::default());
        assert!(matches!(missing, UpdateError::Server(_)), "{missing:?}");
        server.answer(ZIP, Answer::Body(b"x".to_vec()));
        let broken = attempt(&release("0.2.0", b"x"), &Progress::default());
        assert!(matches!(broken, UpdateError::Install(_)), "{broken:?}");
        let progress = Progress::default();
        progress.cancel();
        let cancelled = attempt(&release("0.2.0", b"x"), &progress);
        assert_eq!(cancelled, UpdateError::Cancelled);

        assert!(!s.root().join("work").exists());
        assert_eq!(s.installer.install(), Ok("0.2.0".parse().unwrap()));
        assert_eq!(shown(&s.bundle), "0.2.0");
    }

    #[test]
    fn a_version_that_is_on_disk_already_is_not_downloaded_again() {
        let s = setup();
        s.stage("0.2.0").unwrap();
        s.installer.install().unwrap();
        let before = snapshot(s.dir.path());
        let other = running("0.1.0", &s.bundle);
        let already = Err(UpdateError::AlreadyInstalled("0.2.0".parse().unwrap()));
        assert_eq!(other.begin(&release("0.2.0", b"x")), already);
        assert_eq!(other.begin(&release("0.1.9", b"x")), already);
        assert!(snapshot(s.dir.path()) == before);
        assert!(other.begin(&release("0.3.0", b"x")).is_ok());
    }

    #[test]
    fn a_folder_that_cannot_be_written_to_is_named() {
        for file in ["", "lock"] {
            let s = setup();
            s.make_root("");
            if !file.is_empty() {
                std::fs::write(s.root().join(file), "").unwrap();
            }
            std::fs::set_permissions(s.root(), PermissionsExt::from_mode(0o555)).unwrap();
            let result = s.installer.begin(&release("0.2.0", b"x"));
            std::fs::set_permissions(s.root(), PermissionsExt::from_mode(0o755)).unwrap();
            let Err(UpdateError::Install(why)) = result else {
                panic!("{result:?}");
            };
            assert!(why.contains(s.root().to_str().unwrap()), "{why}");
            assert!(!why.contains("App Management"), "{why}");
            // A failed begin does not keep the lock.
            let other = running("0.1.0", &s.bundle);
            assert!(other.begin(&release("0.2.0", b"x")).is_ok());
        }
    }

    #[test]
    fn a_staged_app_in_a_folder_that_cannot_be_written_to_stays() {
        let s = setup();
        s.stage("0.2.0").unwrap();
        let ready = s.root().join("ready");
        std::fs::set_permissions(&ready, PermissionsExt::from_mode(0o555)).unwrap();
        let result = s.installer.install();
        std::fs::set_permissions(&ready, PermissionsExt::from_mode(0o755)).unwrap();
        let Err(UpdateError::Install(why)) = result else {
            panic!("{result:?}");
        };
        assert!(why.contains(ready.to_str().unwrap()), "{why}");
        assert_eq!(shown(&s.bundle), "0.1.0");
    }

    #[test]
    fn cleaning_up_spares_an_update_on_another_thread() {
        let s = setup();
        let to = s.installer.begin(&release("0.2.0", b"x")).unwrap();
        std::fs::write(&to, "half").unwrap();
        std::thread::scope(|scope| {
            scope.spawn(|| {
                s.installer.clean_up();
                let again = s.installer.begin(&release("0.2.0", b"x"));
                assert_eq!(again, Err(UpdateError::Busy));
                assert_eq!(s.installer.install(), Err(UpdateError::Busy));
            });
        });
        assert_eq!(std::fs::read(&to).unwrap(), b"half", "not removed");
        // The thread that prepares may clean up after its own failure.
        s.installer.clean_up();
        assert!(!s.root().exists());
        // And then the lock is free, also for other threads.
        std::thread::scope(|scope| {
            scope.spawn(|| assert!(s.installer.begin(&release("0.2.0", b"x")).is_ok()));
        });
    }

    #[test]
    fn a_staged_version_waits_and_a_newer_one_replaces_it() {
        let s = setup();
        s.stage("0.2.0").unwrap();
        assert_eq!(s.installer.staged(), Some("0.2.0".parse().unwrap()));
        assert_eq!(shown(&s.bundle), "0.1.0");
        // Staging frees the lock: another thread installs.
        s.stage("0.3.0").unwrap();
        let installed = std::thread::scope(|scope| {
            let install = scope.spawn(|| s.installer.install());
            install.join().unwrap()
        });
        assert_eq!(installed, Ok("0.3.0".parse().unwrap()));
        assert_eq!(shown(&s.bundle), "0.3.0");
    }

    #[test]
    fn leftovers_of_a_download_are_removed_at_the_next() {
        let s = setup();
        s.make_root("work/unpacked/old");
        let to = s.installer.begin(&release("0.2.0", b"x")).unwrap();
        let work = to.parent().unwrap();
        assert_eq!(work, s.root().join("work"));
        assert_eq!(std::fs::read_dir(work).unwrap().count(), 0);
    }

    #[test]
    fn an_older_version_that_is_left_ready_is_never_swapped_back() {
        // As after a crash right after the swap.
        let s = setup();
        let ready = s.root().join("ready");
        for old in ["0.0.9", "0.1.0"] {
            s.make_root("ready");
            app(&ready, ID, old);
            let before = snapshot(&s.bundle);
            assert_eq!(s.installer.staged(), Some(old.parse().unwrap()));
            let current = "0.1.0".parse().unwrap();
            assert_eq!(
                s.installer.install(),
                Err(UpdateError::AlreadyInstalled(current))
            );
            assert!(snapshot(&s.bundle) == before);
            s.installer.clean_up();
            assert!(!s.root().exists());
        }
    }

    #[test]
    fn a_staged_app_that_was_changed_is_not_installed() {
        let s = setup();
        assert!(matches!(
            s.installer.install(),
            Err(UpdateError::Install(_))
        ));
        s.stage("0.2.0").unwrap();
        let before = snapshot(&s.bundle);
        let file = s.root().join("ready/Datadam.app/Contents/Resources/note");
        std::fs::write(file, "changed").unwrap();
        let result = s.installer.install();
        assert!(
            matches!(result, Err(UpdateError::Untrusted(_))),
            "{result:?}"
        );
        assert!(snapshot(&s.bundle) == before);
    }

    #[test]
    fn a_second_datadam_never_loses_the_last_version_that_worked() {
        let s = setup();
        let other = running("0.1.0", &s.bundle);
        s.stage("0.2.0").unwrap();
        s.installer.install().unwrap();
        // Another 0.1.0 is still running, and its download fails.
        let previous = s.root().join("previous/Datadam.app");
        other.begin(&release("0.3.0", b"x")).unwrap();
        other.clean_up();
        assert_eq!(shown(&previous), "0.1.0");
        assert!(!s.root().join("work").exists());
        // Or it installs a newer one, while 0.2.0 was never started.
        s.stage("0.3.0").unwrap();
        other.install().unwrap();
        assert_eq!(shown(&s.bundle), "0.3.0");
        assert_eq!(shown(&previous), "0.1.0");
        assert_eq!(s.installer.staged(), None);
        // Least of all when the app on disk is damaged.
        std::fs::remove_file(s.bundle.join("Contents/Info.plist")).unwrap();
        running("0.3.0", &s.bundle).clean_up();
        assert_eq!(shown(&previous), "0.1.0");
    }

    #[test]
    fn a_version_for_a_newer_macos_or_that_cannot_start_is_refused() {
        for (system_version, mode, expected) in [
            ("99.0", 0o755, "macOS 99.0"),
            ("99", 0o755, "macOS 99"),
            ("new", 0o755, "macOS new"),
            ("13.0", 0o644, "cannot be started"),
        ] {
            let dir = TempDir::new();
            app_with(dir.path(), ID, "0.2.0", system_version, mode);
            let error = fails(expected, &zip(dir.path()), None, None);
            assert!(
                matches!(&error, UpdateError::Install(why) if why.contains(expected)),
                "{error:?}"
            );
        }
    }

    #[test]
    fn versions_of_macos_are_compared_by_number() {
        for (needed, system, enough) in [
            ("13.0", "26.7.3", true),
            ("26.7.3", "26.7.3", true),
            ("26", "26.0.0", true),
            ("26.0.0", "26", true),
            ("26.10", "26.9.1", false),
            ("9.0", "26.0", true),
            ("27.0", "26.7.3", false),
            ("", "26.0", false),
            ("26.x", "27.0", false),
        ] {
            assert_eq!(runs_on(needed, system), enough, "{needed} on {system}");
        }
    }

    #[test]
    fn the_folder_is_only_for_this_user() {
        let s = setup();
        s.installer.begin(&release("0.2.0", b"x")).unwrap();
        let mode = s.root().metadata().unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
        // Made by another user, here root.
        assert!(own_folder(Path::new("/usr/bin")).is_err());
    }

    /// Checks that the installer refuses the folder as it is and leaves
    /// everything in `dir` alone.
    fn refuses_folder(s: &Setup, dir: &Path) {
        let before = (snapshot(s.dir.path()), snapshot(dir));
        let begun = s.installer.begin(&release("0.9.0", b"x"));
        assert!(matches!(begun, Err(UpdateError::Install(_))), "{begun:?}");
        s.installer.clean_up();
        let installed = s.installer.install();
        assert!(
            matches!(installed, Err(UpdateError::Install(_))),
            "{installed:?}"
        );
        assert!((snapshot(s.dir.path()), snapshot(dir)) == before);
    }

    #[test]
    fn a_folder_that_is_removed_during_an_update_does_not_stop_the_next() {
        let s = setup();
        let new = release("0.2.0", b"x");
        let begin_elsewhere =
            || std::thread::scope(|scope| scope.spawn(|| s.installer.begin(&new)).join().unwrap());
        s.installer.begin(&new).unwrap();
        std::fs::remove_dir_all(s.root()).unwrap();
        assert!(s.installer.stage(&new).is_err());
        s.installer.clean_up();
        assert!(begin_elsewhere().is_ok());
    }

    #[test]
    fn a_folder_that_another_datadam_made_anew_is_left_alone() {
        let s = setup();
        let new = release("0.2.0", b"x");
        s.installer.begin(&new).unwrap();
        std::fs::remove_dir_all(s.root()).unwrap();
        let other = running("0.1.0", &s.bundle);
        let to = other.begin(&new).unwrap();
        std::fs::write(&to, "half").unwrap();
        assert!(s.installer.stage(&new).is_err());
        s.installer.clean_up();
        assert_eq!(std::fs::read(&to).unwrap(), b"half", "not removed");
        assert_eq!(s.installer.begin(&new), Err(UpdateError::Busy));
        other.clean_up();
        assert!(s.installer.begin(&new).is_ok());
    }

    #[test]
    fn a_folder_that_is_a_link_is_refused() {
        let s = setup();
        let target = TempDir::new();
        for name in ["work", "ready", "previous"] {
            std::fs::create_dir(target.path().join(name)).unwrap();
            app(&target.path().join(name), ID, "0.9.0");
        }
        std::os::unix::fs::symlink(target.path(), s.root()).unwrap();
        assert_eq!(s.installer.staged(), None);
        refuses_folder(&s, target.path());
    }

    #[test]
    fn a_folder_that_others_can_write_to_is_refused() {
        for mode in [0o777, 0o770, 0o702] {
            let s = setup();
            s.make_root("ready");
            app(&s.root().join("ready"), ID, "0.9.0");
            std::fs::set_permissions(s.root(), PermissionsExt::from_mode(mode)).unwrap();
            assert_eq!(s.installer.staged(), None);
            refuses_folder(&s, s.dir.path());
        }
    }

    #[test]
    fn a_lock_that_is_a_link_is_refused() {
        let s = setup();
        let target = TempDir::new();
        let file = target.path().join("file");
        std::fs::write(&file, "precious").unwrap();
        s.make_root("");
        std::os::unix::fs::symlink(&file, s.root().join("lock")).unwrap();
        refuses_folder(&s, target.path());
    }

    #[test]
    fn many_that_begin_and_clean_up_at_once_only_find_each_other_busy() {
        let s = setup();
        let end = std::time::Instant::now() + std::time::Duration::from_millis(1500);
        std::thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| {
                    let installer = running("0.1.0", &s.bundle);
                    while std::time::Instant::now() < end {
                        match installer.begin(&release("0.2.0", b"x")) {
                            Ok(_) => installer.clean_up(),
                            Err(e) => assert_eq!(e, UpdateError::Busy),
                        }
                    }
                });
            }
        });
    }

    #[test]
    fn starting_an_app_that_is_gone_fails() {
        let dir = TempDir::new();
        let installer = MacInstaller::at(Some(dir.path().join("Datadam.app")));
        let result = installer.relaunch();
        assert!(matches!(result, Err(UpdateError::Install(_))), "{result:?}");
    }

    /// Registers a temporary app with macOS and starts it, so only on request.
    #[test]
    fn relaunching_starts_the_app_with_the_same_home() {
        if std::env::var_os("DATADAM_TEST_UPDATE").is_none() {
            return;
        }
        let s = setup();
        s.installer.relaunch().unwrap();
        let home = PathBuf::from(std::env::var_os("HOME").unwrap());
        let started = home.join("started");
        for _ in 0..50 {
            if started.exists() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        let program = std::fs::read_to_string(&started).unwrap();
        std::fs::remove_file(started).unwrap();
        assert!(program.starts_with(s.bundle.to_str().unwrap()), "{program}");
    }

    #[test]
    fn a_panic_while_downloading_does_not_keep_the_lock() {
        struct Broken;

        impl ReleaseSource for Broken {
            fn ready(&self) -> Result<(), Blocked> {
                Ok(())
            }

            fn latest(&self) -> Result<Release, UpdateError> {
                Err(UpdateError::NoRelease)
            }

            fn fetch(&self, _: &Release, _: &Path, _: &Progress) -> Result<(), UpdateError> {
                panic!("fetch")
            }
        }

        let s = setup();
        let new = release("0.2.0", b"zip");
        let current = "0.1.0".parse().unwrap();
        // On a thread of its own, as the app does.
        std::thread::scope(|scope| {
            let download =
                scope.spawn(|| prepare(&Broken, &s.installer, current, &new, &Progress::default()));
            assert!(download.join().is_err());
        });
        assert_eq!(s.installer.begin(&new).map(drop), Ok(()));
    }
}
