//! The whole way of an update: the real app, made by the real release tool,
//! downloads a newer one from a server on this Mac and replaces itself.
//!
//! Skipped without `DATADAM_TEST_UPDATE=1`: it builds Datadam twice and opens
//! windows. Everything the app touches is in a temporary folder, its home
//! folder too, and the only connection there has no saved password.

#![cfg(all(target_os = "macos", target_arch = "aarch64"))]

use std::collections::{BTreeMap, HashMap};
use std::io::{BufRead as _, BufReader, Write as _};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

#[path = "../src/testing.rs"]
mod testing;

use testing::TempDir;

const OLD: &str = "0.1.0";
const NEW: &str = "0.2.0";

#[test]
fn datadam_updates_itself() {
    if std::env::var_os("DATADAM_TEST_UPDATE").is_none() {
        eprintln!("skipped: set DATADAM_TEST_UPDATE=1 to build and start Datadam");
        return;
    }
    let server = Server::start();
    let made = Made::new(&server);
    an_automatic_update(&server, &made);
    a_download_with_one_changed_byte(&server, &made);
    a_quit_while_unpacking(&server, &made);
}

fn an_automatic_update(server: &Server, made: &Made) {
    server.serve(made, made.zip.clone());
    let mac = Mac::new(made);
    mac.start();
    wait("the update to be ready", || mac.staged());
    assert_eq!(mac.version(), OLD, "the running app is left alone");
    mac.stop();

    mac.start();
    mac.runs_the_new_version();
}

fn a_download_with_one_changed_byte(server: &Server, made: &Made) {
    let mut zip = made.zip.clone();
    let middle = zip.len() / 2;
    zip[middle] ^= 1;
    server.serve(made, zip.clone());

    let mac = Mac::new(made);
    let before = files(&mac.app());
    mac.start();
    // The folder is made before the download starts.
    wait("the download", || server.sent_the_zip());
    wait("the download to be thrown away", || !mac.updates().exists());
    mac.keeps_running();
    mac.stop();

    // The next start looks again, and must not fall for it either.
    server.serve(made, zip);
    mac.start();
    wait("the second download", || server.sent_the_zip());
    wait("the second download to be thrown away", || {
        !mac.updates().exists()
    });
    mac.keeps_running();
    assert!(files(&mac.app()) == before, "the app was changed");
    mac.left_the_connections_alone();
}

fn a_quit_while_unpacking(server: &Server, made: &Made) {
    server.serve(made, made.zip.clone());
    let mac = Mac::new(made);
    let before = files(&mac.app());
    mac.start();
    let running = mac.running();
    let unpacked = mac.updates().join("work/unpacked");
    wait("the unpacking", || size(&unpacked) > 0);
    signal("-KILL", &running);
    let so_far = size(&unpacked);
    println!("quit after {so_far} of {} bytes", made.program_size);
    wait("the app to be gone", || mac.running().is_empty());
    assert!(so_far < made.program_size, "it was unpacked already");
    assert!(!mac.staged());

    // Without a release, so that the clean-up is all that happens.
    server.serve_nothing();
    mac.start();
    wait("the half update to be removed", || !mac.updates().exists());
    mac.keeps_running();
    assert!(files(&mac.app()) == before, "the app was changed");
    mac.stop();

    server.serve(made, made.zip.clone());
    mac.start();
    wait("the update to be ready", || mac.staged());
    mac.stop();
    mac.start();
    mac.runs_the_new_version();
}

/// What the release tool made of the two versions.
struct Made {
    dir: TempDir,
    /// The signed description of the new version.
    update: Vec<u8>,
    zip: Vec<u8>,
    /// The size of the new version's program.
    program_size: u64,
}

impl Made {
    fn new(server: &Server) -> Self {
        let dir = TempDir::new();
        let keys = dir.path().join("keys");
        let tool = Path::new(env!("CARGO_BIN_EXE_datadam-release"));
        let printed = run(Command::new(tool).arg("keygen").arg("--out").arg(&keys));
        let public = printed
            .split_whitespace()
            .find(|word| word.len() == 44 && word.ends_with('='))
            .expect("keygen prints the public key");
        let private = std::fs::read_to_string(keys.join("datadam-update.key")).unwrap();

        // Always the same folder, so that the next run compiles less.
        let work = Path::new(env!("CARGO_TARGET_TMPDIR")).join("update-end-to-end");
        let build = |version: &str| {
            let source = work.join("source");
            copy_source(&source, version);
            run(cargo(&source, &work.join("target"))
                .env("DATADAM_UPDATE_URL", &server.address)
                .env("DATADAM_UPDATE_PUBLIC_KEY", public));
            let built = work.join("target/debug");
            // The next build replaces it.
            let program = dir.path().join(format!("datadam-{version}"));
            std::fs::copy(built.join("datadam"), &program).unwrap();
            let dist = dir.path().join(version);
            let bundle = |tool: &Path| {
                let mut command = Command::new(tool);
                command.arg("bundle").arg("--binary").arg(&program);
                command.arg("--out").arg(&dist);
                command
            };
            let refused = bundle(tool).output().unwrap();
            assert!(!refused.status.success(), "a test build is never released");
            let tool = built.join("datadam-release");
            run(bundle(&tool).arg("--test"));
            (tool, dist, program)
        };
        build(OLD);
        let (tool, dist, program) = build(NEW);
        run(Command::new(tool)
            .arg("sign")
            .arg("--dist")
            .arg(&dist)
            .env("DATADAM_UPDATE_KEY", private.trim()));

        let read = |name: &str| std::fs::read(dist.join(name)).unwrap();
        Self {
            update: read("datadam-macos-arm64.update"),
            zip: read(&format!("Datadam-{NEW}-macos-arm64.zip")),
            program_size: std::fs::metadata(program).unwrap().len(),
            dir,
        }
    }
}

fn cargo(source: &Path, target: &Path) -> Command {
    let mut cargo = Command::new(env!("CARGO"));
    cargo
        .args(["build", "--offline", "--quiet"])
        .args(["-p", "datadam", "-p", "datadam-release"])
        .current_dir(source)
        .env("CARGO_TARGET_DIR", target);
    cargo
}

/// Copies this source to `to`, as `version`.
fn copy_source(to: &Path, version: &str) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let _ = std::fs::remove_dir_all(to);
    let listed = run(Command::new("git").arg("ls-files").current_dir(&root));
    for name in listed.lines() {
        let copy = to.join(name);
        std::fs::create_dir_all(copy.parent().unwrap()).unwrap();
        std::fs::copy(root.join(name), copy).unwrap();
    }
    let manifest = to.join("Cargo.toml");
    let text = std::fs::read_to_string(&manifest).unwrap();
    let line = |version: &str| format!("\nversion = \"{version}\"\n");
    let current = line(env!("CARGO_PKG_VERSION"));
    assert_eq!(text.matches(&current).count(), 1);
    std::fs::write(&manifest, text.replace(&current, &line(version))).unwrap();
    let changes = format!("# Changelog\n\n## {version}\n\n- Made by a test.\n");
    std::fs::write(to.join("CHANGELOG.md"), changes).unwrap();
}

/// A home folder and a folder with Datadam in it, as on a Mac of someone who
/// turned on automatic updates.
struct Mac {
    dir: TempDir,
    connections: String,
}

impl Mac {
    fn new(made: &Made) -> Self {
        let connection = json!({
            "id": 1, "name": "Shop", "driver": "Postgres", "host": "127.0.0.1",
            "port": 1, "user": "me", "save_password": false,
        });
        let mac = Self {
            dir: TempDir::new(),
            connections: json!({ "connections": [connection] }).to_string(),
        };
        std::fs::create_dir_all(mac.config("")).unwrap();
        std::fs::write(mac.config("connections.json"), &mac.connections).unwrap();
        mac.write_settings(&json!({ "auto_update": true }));
        std::fs::create_dir(mac.path("Apps")).unwrap();
        run(Command::new("/usr/bin/ditto")
            .arg(made.dir.path().join(OLD).join("Datadam.app"))
            .arg(mac.app()));
        mac
    }

    /// Without links, because macOS reports the real path of a program.
    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().canonicalize().unwrap().join(name)
    }

    fn app(&self) -> PathBuf {
        self.path("Apps/Datadam.app")
    }

    fn updates(&self) -> PathBuf {
        self.path("Apps/.datadam-update")
    }

    fn config(&self, name: &str) -> PathBuf {
        self.path("Home/Library/Application Support/dev.datadam.datadam")
            .join(name)
    }

    fn settings(&self) -> Value {
        serde_json::from_slice(&std::fs::read(self.config("settings.json")).unwrap()).unwrap()
    }

    fn write_settings(&self, settings: &Value) {
        std::fs::write(self.config("settings.json"), settings.to_string()).unwrap();
    }

    fn version(&self) -> String {
        let printed = run(Command::new("/usr/bin/plutil")
            .args(["-extract", "CFBundleShortVersionString", "raw", "-o", "-"])
            .arg(self.app().join("Contents/Info.plist")));
        printed.trim().into()
    }

    fn staged(&self) -> bool {
        self.updates().join("ready/Datadam.app").exists() && !self.updates().join("work").exists()
    }

    /// The process ids of this copy of Datadam, and of no other.
    fn running(&self) -> Vec<String> {
        let program = self.app().join("Contents/MacOS/datadam");
        let found = Command::new("/usr/bin/pgrep")
            .arg("-f")
            .arg(program)
            .output()
            .unwrap();
        let found = String::from_utf8(found.stdout).unwrap();
        found.lines().map(Into::into).collect()
    }

    /// Opens Datadam as the Finder does, with the temporary home folder.
    fn start(&self) {
        let mut home = std::ffi::OsString::from("HOME=");
        home.push(self.path("Home"));
        run(Command::new("/usr/bin/open")
            .args(["-n", "--env"])
            .arg(home)
            .arg(self.app()));
        wait("Datadam to start", || !self.running().is_empty());
    }

    fn stop(&self) {
        signal("-TERM", &self.running());
        wait("Datadam to stop", || self.running().is_empty());
    }

    fn keeps_running(&self) {
        let before = self.running();
        std::thread::sleep(Duration::from_secs(2));
        assert_eq!(before.len(), 1);
        assert_eq!(self.running(), before);
        assert_eq!(self.version(), OLD);
    }

    fn runs_the_new_version(&self) {
        wait("the new version", || self.version() == NEW);
        // Only the new version removes the folder with the old one in it.
        wait("the old version to be removed", || !self.updates().exists());
        wait("the old version to quit", || self.running().len() == 1);
        let running = self.running();
        std::thread::sleep(Duration::from_secs(2));
        assert_eq!(self.running(), running, "the new version keeps running");
        run(Command::new("/usr/bin/codesign")
            .args(["--verify", "--strict"])
            .arg(self.app()));
        assert_eq!(self.settings()["auto_update"], true);
        self.left_the_connections_alone();
    }

    fn left_the_connections_alone(&self) {
        let now = std::fs::read_to_string(self.config("connections.json")).unwrap();
        assert_eq!(now, self.connections);
    }
}

impl Drop for Mac {
    fn drop(&mut self) {
        // After a failure a restart can be going on, so it looks again.
        for _ in 0..3 {
            signal("-KILL", &self.running());
            std::thread::sleep(Duration::from_millis(300));
        }
        // Otherwise macOS remembers this copy as a Datadam to open.
        let _ = Command::new(
            "/System/Library/Frameworks/CoreServices.framework/Frameworks/\
             LaunchServices.framework/Support/lsregister",
        )
        .arg("-u")
        .arg(self.app())
        .output();
    }
}

fn signal(signal: &str, processes: &[String]) {
    if !processes.is_empty() {
        // One that is gone already is fine.
        let _ = Command::new("/bin/kill")
            .arg(signal)
            .args(processes)
            .output();
    }
}

/// Runs a program that must succeed, and gives what it printed.
fn run(command: &mut Command) -> String {
    let output = command.output().unwrap();
    // Not the whole command: its environment can hold the key.
    assert!(
        output.status.success(),
        "{:?} failed: {}",
        command.get_program(),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

fn wait(what: &str, done: impl Fn() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(
            start.elapsed() < Duration::from_secs(60),
            "waited too long for {what}"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// Every file in `dir`, with what is in it.
fn files(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut found = BTreeMap::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            found.extend(files(&path));
        } else {
            let bytes = std::fs::read(&path).unwrap();
            found.insert(path, bytes);
        }
    }
    found
}

/// The size of what is in `path` now, while another program is writing it.
fn size(path: &Path) -> u64 {
    match std::fs::read_dir(path) {
        Ok(entries) => entries.flatten().map(|entry| size(&entry.path())).sum(),
        Err(_) => std::fs::symlink_metadata(path).map_or(0, |file| file.len()),
    }
}

/// Serves the release files, on this Mac only.
struct Server {
    address: String,
    state: Arc<Mutex<Served>>,
}

#[derive(Default)]
struct Served {
    files: HashMap<String, Vec<u8>>,
    asked: Vec<String>,
}

fn zip_path() -> String {
    format!("/download/v{NEW}/Datadam-{NEW}-macos-arm64.zip")
}

impl Server {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let state = Arc::<Mutex<Served>>::default();
        let served = state.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                // An app that quits in the middle closes its connection.
                let _ = answer(stream.unwrap(), &served);
            }
        });
        Self { address, state }
    }

    /// Serves the new version with `zip` as its download.
    fn serve(&self, made: &Made, zip: Vec<u8>) {
        let update = "/latest/download/datadam-macos-arm64.update";
        *self.state.lock().unwrap() = Served {
            files: HashMap::from([(update.into(), made.update.clone()), (zip_path(), zip)]),
            asked: Vec::new(),
        };
    }

    fn serve_nothing(&self) {
        *self.state.lock().unwrap() = Served::default();
    }

    fn sent_the_zip(&self) -> bool {
        self.state.lock().unwrap().asked.contains(&zip_path())
    }
}

fn answer(mut stream: TcpStream, served: &Mutex<Served>) -> std::io::Result<()> {
    let mut lines = BufReader::new(stream.try_clone()?).lines();
    let first = lines.next().transpose()?.unwrap_or_default();
    let path = first.split(' ').nth(1).unwrap_or_default().to_owned();
    while lines.next().transpose()?.is_some_and(|l| !l.is_empty()) {}

    let body = {
        let mut served = served.lock().unwrap();
        let body = served.files.get(&path).cloned();
        served.asked.push(path);
        body
    };
    let status = if body.is_some() {
        "200 OK"
    } else {
        "404 Not Found"
    };
    let body = body.unwrap_or_default();
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    )?;
    stream.write_all(&body)
}
