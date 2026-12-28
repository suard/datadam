//! Releases on GitHub, behind [`ReleaseSource`].

use std::fs::File;
use std::io::{ErrorKind, Read, Write as _};
use std::net::IpAddr;
use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::{RecvTimeoutError, SyncSender, sync_channel};
use std::time::Duration;

use datadam_core::domain::update::{Blocked, Progress, Release};
use datadam_core::error::UpdateError;
use datadam_core::ports::ReleaseSource;
use ring::digest::{Context, SHA256};
use ureq::http::{Response, Uri, header};
use ureq::tls::TlsConfig;
use ureq::{Agent, Body};

use crate::envelope;

/// GitHub needs two.
const MAX_REDIRECTS: usize = 10;

const BLOCK: usize = 64 * 1024;

/// How often a download looks whether it was cancelled.
const LOOK: Duration = Duration::from_millis(100);

/// How long to wait before giving up.
struct Waits {
    connect: Duration,
    /// For the first answer to a request.
    answer: Duration,
    /// For the next part of a download.
    data: Duration,
}

/// The releases of one repo on GitHub. Reads the public web pages, not the
/// API: that allows only 60 calls an hour for a whole office.
pub struct GitHubReleases {
    base: String,
    keys: Vec<Vec<u8>>,
    platform: Option<&'static str>,
    waits: Waits,
}

impl GitHubReleases {
    /// Datadam's own releases, verified with the keys in this build.
    pub fn system() -> Self {
        Self::at(envelope::base_url().into(), envelope::public_keys())
    }

    /// The releases under `base`. That may only be plain `http` on this
    /// machine itself, for tests.
    pub fn at(base: String, keys: Vec<Vec<u8>>) -> Self {
        Self {
            base,
            keys,
            platform: envelope::platform(),
            waits: Waits {
                connect: Duration::from_secs(10),
                answer: Duration::from_secs(20),
                data: Duration::from_secs(30),
            },
        }
    }

    /// Gives up soon, and has the same rules on a machine without releases.
    #[cfg(test)]
    pub fn with_short_waits(base: String, keys: Vec<Vec<u8>>) -> Self {
        let short = Duration::from_millis(500);
        Self {
            platform: Some("macos-arm64"),
            waits: Waits {
                connect: short,
                answer: short,
                data: short,
            },
            ..Self::at(base, keys)
        }
    }

    /// `path` is under the base address. `whole` limits the time for the whole
    /// body, however steadily it comes in.
    fn request(&self, path: &str, whole: Option<Duration>) -> Request {
        Request {
            agent: self.agent(whole),
            base: self.base.clone(),
            url: format!("{}/{path}", self.base),
        }
    }

    fn agent(&self, whole: Option<Duration>) -> Agent {
        #[expect(
            deprecated,
            reason = "only lacks post-quantum algorithms; the alternative needs a C toolchain"
        )]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let tls = TlsConfig::builder()
            .unversioned_rustls_crypto_provider(provider)
            .build();
        let config = Agent::config_builder()
            .tls_config(tls)
            .user_agent(concat!("Datadam/", env!("CARGO_PKG_VERSION")))
            .http_status_as_error(false)
            // `Request::send` follows them, to check each address.
            .max_redirects(0)
            .max_redirects_will_error(false)
            .timeout_resolve(Some(self.waits.connect))
            .timeout_connect(Some(self.waits.connect))
            .timeout_send_request(Some(self.waits.answer))
            .timeout_recv_response(Some(self.waits.answer))
            // Starts again with each part: a slow download may take long.
            .timeout_per_read(Some(self.waits.data))
            .timeout_recv_body(whole)
            .build();
        config.new_agent()
    }
}

/// One GET, on its own so that a thread can take it along.
struct Request {
    agent: Agent,
    base: String,
    url: String,
}

impl Request {
    /// The answer after any redirects: always a 200.
    fn send(self) -> Result<Response<Body>, UpdateError> {
        let mut url = self.url;
        for _ in 0..=MAX_REDIRECTS {
            if !allowed(&url, &self.base) {
                return Err(UpdateError::Server(format!("Unsafe address: {url}")));
            }
            let response = self.agent.get(&url).call().map_err(no_answer)?;
            match response.status().as_u16() {
                200 => return Ok(response),
                404 => return Err(UpdateError::NoRelease),
                301 | 302 | 303 | 307 | 308 => url = redirect(&url, &response)?,
                status => return Err(UpdateError::Server(format!("Status {status} for {url}"))),
            }
        }
        Err(UpdateError::Server("Too many redirects".into()))
    }
}

/// Where `response`, the answer from `from`, refers to.
fn redirect(from: &str, response: &Response<Body>) -> Result<String, UpdateError> {
    let to = response
        .headers()
        .get(header::LOCATION)
        .and_then(|to| to.to_str().ok())
        .ok_or_else(|| UpdateError::Server(format!("A redirect to nowhere from {from}")))?;
    let same_server = to.starts_with('/') && !to.starts_with("//");
    match from.parse::<Uri>().map(Uri::into_parts) {
        Ok(parts) if same_server => match (parts.scheme, parts.authority) {
            (Some(scheme), Some(server)) => Ok(format!("{scheme}://{server}{to}")),
            _ => Err(UpdateError::Server(format!("Not an address: {from}"))),
        },
        // `allowed` refuses what is not a full address.
        _ => Ok(to.into()),
    }
}

/// Only `https`, or plain `http` on this machine when the base is that too.
fn allowed(url: &str, base: &str) -> bool {
    let is = |url: &str, scheme: &str, loopback: bool| {
        let Ok(uri) = url.parse::<Uri>() else {
            return false;
        };
        let Some(host) = uri.host() else {
            return false;
        };
        let ip = host.trim_matches(['[', ']']).parse::<IpAddr>();
        uri.scheme_str() == Some(scheme) && (!loopback || ip.is_ok_and(|ip| ip.is_loopback()))
    };
    is(url, "https", false) || (is(url, "http", true) && is(base, "http", true))
}

/// Why a request failed before there was an answer.
fn no_answer(error: ureq::Error) -> UpdateError {
    use ureq::Error::{ConnectionFailed, HostNotFound, Io, Rustls, Timeout, Tls};
    let text = error.to_string();
    match error {
        // A wrong certificate too: that is not our server, but for example
        // the login page of a hotel.
        Io(_) | Timeout(_) | HostNotFound | ConnectionFailed | Tls(_) | Rustls(_) => {
            UpdateError::Unreachable(text)
        }
        _ => UpdateError::Server(text),
    }
}

fn broken_off(error: std::io::Error) -> UpdateError {
    UpdateError::Unreachable(format!("The download broke off: {error}"))
}

fn not_written(to: &Path, error: std::io::Error) -> UpdateError {
    match error.kind() {
        ErrorKind::StorageFull | ErrorKind::QuotaExceeded => UpdateError::DiskFull,
        _ => UpdateError::Install(format!("Writing {} failed: {error}", to.display())),
    }
}

fn untrusted(what: impl Into<String>) -> UpdateError {
    UpdateError::Untrusted(what.into())
}

impl ReleaseSource for GitHubReleases {
    fn ready(&self) -> Result<(), Blocked> {
        if self.platform.is_none() {
            Err(Blocked::Platform)
        } else if self.keys.is_empty() {
            Err(Blocked::NoKey)
        } else {
            Ok(())
        }
    }

    fn latest(&self) -> Result<Release, UpdateError> {
        let platform = self
            .platform
            .ok_or_else(|| untrusted("There are no releases for this system"))?;
        let response = self
            .request(
                &format!("latest/download/datadam-{platform}.update"),
                Some(self.waits.data),
            )
            .send()?;
        let mut bytes = Vec::new();
        response
            .into_body()
            .into_reader()
            .take(envelope::MAX_LEN as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(broken_off)?;
        let text =
            String::from_utf8(bytes).map_err(|_| untrusted("The update file is not text"))?;

        let payload = envelope::open(&text, &self.keys)?;
        let release: Release = serde_json::from_str(payload)
            .map_err(|e| untrusted(format!("The update file cannot be read: {e}")))?;
        release.check()?;
        if release.platform != platform {
            return Err(untrusted(format!(
                "The release is for {}, not for {platform}",
                release.platform
            )));
        }
        Ok(release)
    }

    fn fetch(&self, release: &Release, to: &Path, progress: &Progress) -> Result<(), UpdateError> {
        // The file name becomes a part of the address.
        release.check()?;
        let request = self.request(
            &format!("download/v{}/{}", release.version, release.file),
            None,
        );
        let mut file = File::create(to).map_err(|e| not_written(to, e))?;

        // The network is read on a thread of its own, so that cancelling (and
        // with it quitting) never waits for a server that says nothing. After
        // a cancel the thread ends by itself, at its next block or time limit.
        let (sender, blocks) = sync_channel(4);
        std::thread::spawn(move || download(request, &sender));

        let mut hash = Context::new(&SHA256);
        let mut left = release.size;
        loop {
            if progress.is_cancelled() {
                return Err(UpdateError::Cancelled);
            }
            let block: Vec<u8> = match blocks.recv_timeout(LOOK) {
                Ok(block) => block?,
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => break,
            };
            let len = block.len() as u64;
            if len > left {
                return Err(untrusted("The download is larger than it should be"));
            }
            left -= len;
            hash.update(&block);
            file.write_all(&block).map_err(|e| not_written(to, e))?;
            progress.add(len);
        }
        if left > 0 {
            return Err(untrusted("The download is smaller than it should be"));
        }
        if envelope::hex(hash.finish().as_ref()) != release.sha256 {
            return Err(untrusted("The download has another hash"));
        }
        file.sync_all().map_err(|e| not_written(to, e))
    }
}

/// Sends the answer to `request` in blocks. Stops when nobody listens.
fn download(request: Request, blocks: &SyncSender<Result<Vec<u8>, UpdateError>>) {
    let response = match request.send() {
        Ok(response) => response,
        // The release exists, only its file does not.
        Err(UpdateError::NoRelease) => {
            let missing = UpdateError::Server("The file of the release is missing".into());
            let _ = blocks.send(Err(missing));
            return;
        }
        Err(e) => {
            let _ = blocks.send(Err(e));
            return;
        }
    };
    let mut body = response.into_body().into_reader();
    loop {
        let mut block = vec![0; BLOCK];
        let result = match body.read(&mut block) {
            Ok(0) => return,
            Ok(n) => {
                block.truncate(n);
                Ok(block)
            }
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => Err(broken_off(e)),
        };
        let stop = result.is_err();
        if blocks.send(result).is_err() || stop {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use ring::signature::Ed25519KeyPair;

    use super::*;
    use crate::testing::{Answer, Server, TempDir, release, sealed, throwaway_key};

    const LATEST: &str = "/latest/download/datadam-macos-arm64.update";
    const ZIP: &str = "/download/v0.2.0/Datadam-0.2.0-macos-arm64.zip";

    struct Setup {
        server: Server,
        source: GitHubReleases,
        key: Ed25519KeyPair,
    }

    fn setup() -> Setup {
        let server = Server::start();
        let (key, public) = throwaway_key();
        let source = GitHubReleases::with_short_waits(server.base.clone(), vec![public]);
        Setup {
            server,
            source,
            key,
        }
    }

    /// Downloads a release of `zip`, while the server gives `answer`.
    fn fetch(zip: &[u8], answer: Answer) -> (Result<(), UpdateError>, Vec<u8>, u64) {
        let s = setup();
        s.server.answer(ZIP, answer);
        let dir = TempDir::new();
        let to = dir.path().join("zip");
        let progress = Progress::default();
        let result = s.source.fetch(&release("0.2.0", zip), &to, &progress);
        let written = std::fs::read(to).unwrap_or_default();
        (result, written, progress.done())
    }

    fn untrusted<T>(result: &Result<T, UpdateError>) -> bool {
        matches!(result, Err(UpdateError::Untrusted(_)))
    }

    #[test]
    fn the_newest_release_is_read_after_a_redirect() {
        let s = setup();
        let newest = release("0.2.0", b"zip");
        let file = "/download/v0.2.0/datadam-macos-arm64.update";
        // GitHub gives a full address; a path alone is valid too.
        s.server
            .answer(LATEST, Answer::Redirect(format!("{}/a", s.server.base)));
        s.server.answer("/a", Answer::Redirect(file.into()));
        s.server.answer(file, Answer::Body(sealed(&newest, &s.key)));
        assert_eq!(s.source.latest(), Ok(newest));
    }

    #[test]
    fn a_request_says_only_which_datadam_asks() {
        let s = setup();
        let _ = s.source.latest();
        let requests = s.server.requests();
        assert_eq!(requests.len(), 1);
        let mut names: Vec<String> = requests[0]
            .lines()
            .skip(1)
            .map(|line| line.split(':').next().unwrap().to_lowercase())
            .collect();
        names.sort();
        names.retain(|name| name != "accept" && name != "accept-encoding");
        assert_eq!(names, ["host", "user-agent"], "{}", requests[0]);
        let agent = format!("Datadam/{}", env!("CARGO_PKG_VERSION"));
        assert!(requests[0].contains(&agent), "{}", requests[0]);
    }

    #[test]
    fn other_answers_are_told_apart() {
        let s = setup();
        assert_eq!(s.source.latest(), Err(UpdateError::NoRelease));
        for status in [500, 403, 204] {
            s.server.answer(LATEST, Answer::Status(status));
            let result = s.source.latest();
            assert!(
                matches!(result, Err(UpdateError::Server(_))),
                "{status}: {result:?}"
            );
        }
        s.server.answer(LATEST, Answer::Redirect(LATEST.into()));
        assert!(matches!(s.source.latest(), Err(UpdateError::Server(_))));
    }

    #[test]
    fn a_server_that_is_gone_or_silent_is_unreachable() {
        let s = setup();
        for answer in [
            Answer::Silent,
            Answer::Stall(b"datadam".to_vec()),
            Answer::Drip,
        ] {
            s.server.answer(LATEST, answer);
            let start = Instant::now();
            let result = s.source.latest();
            assert!(
                matches!(result, Err(UpdateError::Unreachable(_))),
                "{result:?}"
            );
            assert!(start.elapsed() < Duration::from_secs(5));
        }
        // A port that was just free.
        let port = {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            listener.local_addr().unwrap()
        };
        let gone = GitHubReleases {
            platform: Some("macos-arm64"),
            ..GitHubReleases::at(format!("http://{port}"), vec![vec![1; 32]])
        };
        let result = gone.latest();
        assert!(
            matches!(result, Err(UpdateError::Unreachable(_))),
            "{result:?}"
        );
    }

    #[test]
    fn a_description_that_cannot_be_trusted_is_refused() {
        let s = setup();
        let (other_key, _) = throwaway_key();
        let good = release("0.2.0", b"zip");
        let mut changed = sealed(&good, &s.key);
        *changed.last_mut().unwrap() ^= 1;
        let other_platform = Release {
            platform: "macos-x64".into(),
            ..good.clone()
        };
        let unsafe_name = Release {
            file: "../x.zip".into(),
            ..good.clone()
        };
        for body in [
            sealed(&good, &other_key),
            changed,
            sealed(&other_platform, &s.key),
            sealed(&unsafe_name, &s.key),
            crate::envelope::seal("{}", &s.key).into_bytes(),
            b"<html>".to_vec(),
            vec![0xff; 100],
            vec![b'a'; 70_000],
            vec![],
        ] {
            s.server.answer(LATEST, Answer::Body(body.clone()));
            let result = s.source.latest();
            assert!(
                untrusted(&result),
                "{result:?}: {}",
                String::from_utf8_lossy(&body[..body.len().min(200)])
            );
        }
    }

    #[test]
    fn a_download_is_written_and_counted() {
        let zip: Vec<u8> = (0..300_000u32).map(|i| (i % 251) as u8).collect();
        let (result, written, done) = fetch(&zip, Answer::Body(zip.clone()));
        assert_eq!(result, Ok(()));
        assert!(written == zip);
        assert_eq!(done, 300_000);
    }

    #[test]
    fn a_download_with_another_size_or_hash_is_refused() {
        let (result, written, _) = fetch(b"12345", Answer::Body(b"1234567".to_vec()));
        assert!(untrusted(&result), "{result:?}");
        assert!(written.len() <= 5, "stops at the promised size");
        let (result, ..) = fetch(b"12345", Answer::Body(b"1234".to_vec()));
        assert!(untrusted(&result), "{result:?}");
        let (result, ..) = fetch(b"12345", Answer::Body(b"12346".to_vec()));
        assert!(untrusted(&result), "{result:?}");
    }

    #[test]
    fn a_download_that_fails_or_stops_gives_an_error() {
        let (result, ..) = fetch(b"12345", Answer::CutOff(5, b"123".to_vec()));
        assert!(
            matches!(result, Err(UpdateError::Unreachable(_))),
            "{result:?}"
        );
        let (result, ..) = fetch(b"12345", Answer::Stall(b"123".to_vec()));
        assert!(
            matches!(result, Err(UpdateError::Unreachable(_))),
            "{result:?}"
        );
        // Not `NoRelease`: there is one, but its file is missing.
        for status in [404, 500] {
            let (result, ..) = fetch(b"12345", Answer::Status(status));
            assert!(matches!(result, Err(UpdateError::Server(_))), "{result:?}");
        }
    }

    #[test]
    fn a_download_that_cannot_be_written_gives_an_error() {
        let s = setup();
        s.server.answer(ZIP, Answer::Body(b"12345".to_vec()));
        let to = Path::new("/nonexistent/zip");
        let result = s
            .source
            .fetch(&release("0.2.0", b"12345"), to, &Progress::default());
        assert!(matches!(result, Err(UpdateError::Install(_))), "{result:?}");
    }

    #[test]
    fn cancelling_does_not_wait_for_a_server_that_is_silent() {
        for answer in [Answer::Silent, Answer::Stall(b"123".to_vec())] {
            let mut s = setup();
            s.source.waits.answer = Duration::from_secs(60);
            s.source.waits.data = Duration::from_secs(60);
            s.server.answer(ZIP, answer);
            let dir = TempDir::new();
            let progress = Progress::default();
            let start = Instant::now();
            let result = std::thread::scope(|scope| {
                scope.spawn(|| {
                    std::thread::sleep(Duration::from_millis(200));
                    progress.cancel();
                });
                let to = dir.path().join("zip");
                s.source.fetch(&release("0.2.0", b"12345"), &to, &progress)
            });
            assert_eq!(result, Err(UpdateError::Cancelled));
            assert!(start.elapsed() < Duration::from_secs(5));
        }
    }

    #[test]
    fn a_redirect_to_plain_http_elsewhere_is_refused() {
        let s = setup();
        // An address for documentation: nothing answers there.
        let to = "http://192.0.2.1/x";
        s.server.answer(LATEST, Answer::Redirect(to.into()));
        s.server.answer(ZIP, Answer::Redirect(to.into()));
        let start = Instant::now();
        let result = s.source.latest();
        assert!(matches!(result, Err(UpdateError::Server(_))), "{result:?}");
        let dir = TempDir::new();
        let to = dir.path().join("zip");
        let result = s
            .source
            .fetch(&release("0.2.0", b"1"), &to, &Progress::default());
        assert!(matches!(result, Err(UpdateError::Server(_))), "{result:?}");
        assert!(start.elapsed() < Duration::from_millis(400), "not tried");
    }

    #[test]
    fn plain_http_is_only_for_a_loopback_base() {
        let real = "https://github.com/suard/nos-data-dam/releases";
        let test = "http://127.0.0.1:8000";
        assert!(allowed("https://example.com/x", real));
        assert!(allowed("https://example.com/x", test));
        assert!(allowed("http://127.0.0.1:9/x", test));
        assert!(allowed("http://[::1]:9/x", "http://[::1]:9"));
        assert!(!allowed("http://127.0.0.1:9/x", real));
        assert!(!allowed("http://github.com/x", real));
        assert!(!allowed("http://github.com/x", test));
        assert!(!allowed("http://127.0.0.1@example.com/x", test));
        assert!(!allowed("http://127.0.0.1.example.com/x", test));
        assert!(!allowed("http://192.168.0.1/x", "http://192.168.0.1"));
        assert!(!allowed("ftp://127.0.0.1/x", test));
        assert!(!allowed("file:///etc/passwd", test));
        assert!(!allowed("", test));
    }

    #[test]
    fn without_a_key_or_a_platform_it_is_not_ready() {
        let source = |platform, keys| GitHubReleases {
            platform,
            ..GitHubReleases::at("https://example.com".into(), keys)
        };
        let key = vec![vec![1; 32]];
        assert_eq!(source(Some("macos-arm64"), key.clone()).ready(), Ok(()));
        assert_eq!(
            source(Some("macos-arm64"), vec![]).ready(),
            Err(Blocked::NoKey)
        );
        assert_eq!(source(None, key).ready(), Err(Blocked::Platform));
        assert_eq!(source(None, vec![]).ready(), Err(Blocked::Platform));
    }
}
