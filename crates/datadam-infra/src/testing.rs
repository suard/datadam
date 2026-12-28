//! Shared by the tests of the update adapters: a folder that goes away, a
//! signing key that exists only during the test, and a web server on this
//! machine.

use std::collections::HashMap;
use std::io::{BufRead as _, BufReader, Write as _};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use datadam_core::domain::update::Release;
use ring::digest::{SHA256, digest};
use ring::signature::{Ed25519KeyPair, KeyPair as _};

use crate::envelope;

/// A folder that is removed after the test.
pub struct TempDir(PathBuf);

impl TempDir {
    pub fn new() -> Self {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let count = COUNT.fetch_add(1, Ordering::Relaxed);
        let name = format!("datadam-infra-{}-{count}", std::process::id());
        let dir = std::env::temp_dir().join(name);
        std::fs::create_dir(&dir).unwrap();
        // Without symbolic links, as the system reports paths.
        Self(dir.canonicalize().unwrap())
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A new private key and its public half.
pub fn throwaway_key() -> (Ed25519KeyPair, Vec<u8>) {
    let pkcs8 = Ed25519KeyPair::generate_pkcs8(&ring::rand::SystemRandom::new()).unwrap();
    let key = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap();
    let public = key.public_key().as_ref().to_vec();
    (key, public)
}

/// Describes `zip` as the release tool does.
pub fn release(version: &str, zip: &[u8]) -> Release {
    let hash = digest(&SHA256, zip);
    Release {
        version: version.parse().unwrap(),
        platform: "macos-arm64".into(),
        file: format!("Datadam-{version}-macos-arm64.zip"),
        size: zip.len() as u64,
        sha256: hash.as_ref().iter().map(|b| format!("{b:02x}")).collect(),
        notes: "- Faster".into(),
    }
}

pub fn sealed(release: &Release, key: &Ed25519KeyPair) -> Vec<u8> {
    envelope::seal(&serde_json::to_string(release).unwrap(), key).into_bytes()
}

#[derive(Clone)]
pub enum Answer {
    Body(Vec<u8>),
    Status(u16),
    Redirect(String),
    /// Promises this many bytes, sends these, and closes.
    CutOff(usize, Vec<u8>),
    /// Never answers.
    Silent,
    /// Sends headers and these bytes, and then nothing more.
    Stall(Vec<u8>),
    /// Sends a byte every 100 ms, for as long as the client listens.
    Drip,
}

/// Answers by path until it is dropped. Every other path gives 404.
pub struct Server {
    pub base: String,
    answers: Arc<Mutex<HashMap<String, Answer>>>,
    requests: Arc<Mutex<Vec<String>>>,
    /// Connections that must stay open.
    held: Arc<Mutex<Vec<TcpStream>>>,
}

impl Server {
    pub fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let server = Self {
            base: format!("http://{}", listener.local_addr().unwrap()),
            answers: Arc::default(),
            requests: Arc::default(),
            held: Arc::default(),
        };
        let answers = Arc::downgrade(&server.answers);
        let requests = server.requests.clone();
        let held = server.held.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let Some(answers) = answers.upgrade() else {
                    break;
                };
                serve(stream, &answers, &requests, &held);
            }
        });
        server
    }

    pub fn answer(&self, path: &str, answer: Answer) {
        self.answers.lock().unwrap().insert(path.into(), answer);
    }

    /// The requests so far, headers included.
    pub fn requests(&self) -> Vec<String> {
        self.requests.lock().unwrap().clone()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.answers = Arc::default();
        // Wakes the thread, which then sees that the answers are gone.
        let _ = TcpStream::connect(self.base.trim_start_matches("http://"));
    }
}

fn serve(
    mut stream: TcpStream,
    answers: &Mutex<HashMap<String, Answer>>,
    requests: &Mutex<Vec<String>>,
    held: &Mutex<Vec<TcpStream>>,
) {
    let mut lines = BufReader::new(stream.try_clone().unwrap()).lines();
    let head: Vec<String> = lines
        .by_ref()
        .map_while(Result::ok)
        .take_while(|line| !line.is_empty())
        .collect();
    let Some(path) = head.first().and_then(|line| line.split(' ').nth(1)) else {
        return;
    };
    let answer = answers.lock().unwrap().get(path).cloned();
    requests.lock().unwrap().push(head.join("\n"));
    let ok = |len: usize| {
        format!("HTTP/1.1 200 OK\r\nContent-Length: {len}\r\nConnection: close\r\n\r\n")
    };
    let empty = |status: u16, more: &str| {
        format!("HTTP/1.1 {status} X\r\nContent-Length: 0\r\nConnection: close\r\n{more}\r\n")
    };
    let (head, body) = match &answer {
        None => (empty(404, ""), &[][..]),
        Some(Answer::Status(status)) => (empty(*status, ""), &[][..]),
        Some(Answer::Redirect(to)) => (empty(302, &format!("Location: {to}\r\n")), &[][..]),
        Some(Answer::Body(body)) => (ok(body.len()), &body[..]),
        Some(Answer::CutOff(len, body)) => (ok(*len), &body[..]),
        Some(Answer::Silent) => (String::new(), &[][..]),
        Some(Answer::Drip) => (ok(1_000_000), &[][..]),
        Some(Answer::Stall(body)) => (ok(body.len() + 1000), &body[..]),
    };
    // The client may be gone already.
    let _ = stream.write_all(&[head.as_bytes(), body].concat());
    if matches!(answer, Some(Answer::Drip)) {
        std::thread::spawn(move || {
            while stream.write_all(b"x").is_ok() {
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
        });
        return;
    }
    if matches!(answer, Some(Answer::Silent | Answer::Stall(_))) {
        held.lock().unwrap().push(stream);
    }
}
