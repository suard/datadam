//! Updates, and quitting while one runs.

use super::*;

/// An installer whose clean-up takes a while, and that refuses to begin
/// meanwhile.
#[derive(Default)]
struct SlowCleanUp {
    inner: FakeInstaller,
    cleaning: AtomicBool,
}

impl Installer for SlowCleanUp {
    fn ready(&self) -> Result<(), Blocked> {
        self.inner.ready()
    }
    fn begin(&self, release: &Release) -> Result<PathBuf, UpdateError> {
        if self.cleaning.load(Ordering::SeqCst) {
            return Err(UpdateError::Busy);
        }
        self.inner.begin(release)
    }
    fn stage(&self, release: &Release) -> Result<(), UpdateError> {
        self.inner.stage(release)
    }
    fn staged(&self) -> Option<Version> {
        self.inner.staged()
    }
    fn install(&self) -> Result<Version, UpdateError> {
        self.inner.install()
    }
    fn relaunch(&self) -> Result<(), UpdateError> {
        self.inner.relaunch()
    }
    fn clean_up(&self) {
        self.cleaning.store(true, Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(100));
        self.inner.clean_up();
        self.cleaning.store(false, Ordering::SeqCst);
    }
}

const SLOW: Duration = Duration::from_millis(300);

/// Takes `SLOW` for everything, and tells when it has begun and ended.
#[derive(Default)]
struct Slow {
    begun: AtomicBool,
    ended: AtomicBool,
}

impl Slow {
    fn work(&self) {
        self.begun.store(true, Ordering::SeqCst);
        std::thread::sleep(SLOW);
        self.ended.store(true, Ordering::SeqCst);
    }
}

impl ReleaseSource for Slow {
    fn ready(&self) -> Result<(), Blocked> {
        Ok(())
    }
    fn latest(&self) -> Result<Release, UpdateError> {
        self.work();
        Ok(release())
    }
    fn fetch(&self, _: &Release, _: &Path, _: &Progress) -> Result<(), UpdateError> {
        self.work();
        Ok(())
    }
}

impl Installer for Slow {
    fn ready(&self) -> Result<(), Blocked> {
        Ok(())
    }
    fn begin(&self, _: &Release) -> Result<PathBuf, UpdateError> {
        Ok(PathBuf::new())
    }
    fn stage(&self, _: &Release) -> Result<(), UpdateError> {
        Ok(())
    }
    fn staged(&self) -> Option<Version> {
        None
    }
    fn install(&self) -> Result<Version, UpdateError> {
        self.work();
        Ok(release().version)
    }
    fn relaunch(&self) -> Result<(), UpdateError> {
        self.work();
        Ok(())
    }
    fn clean_up(&self) {
        self.work();
    }
}

/// Runs `req` and drops the runtime meanwhile, as quitting does. Returns
/// how long that took, and whether the work was done.
fn quit_during(req: Request) -> (Duration, bool) {
    let slow = Arc::new(Slow::default());
    let worker = Worker::new(Ports {
        releases: slow.clone(),
        installer: slow.clone(),
        ..ports()
    });
    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime.spawn(worker.run(req));
    while !slow.begun.load(Ordering::SeqCst) {
        std::thread::sleep(Duration::from_millis(1));
    }
    let quit = Instant::now();
    drop(runtime);
    (quit.elapsed(), slow.ended.load(Ordering::SeqCst))
}

/// [`quit_during`] for each request, side by side.
fn at_once<const N: usize>(reqs: [Request; N]) -> impl Iterator<Item = (String, Duration, bool)> {
    let threads = reqs.map(|req| {
        std::thread::spawn(move || {
            let what = format!("{req:?}");
            let (took, done) = quit_during(req);
            (what, took, done)
        })
    });
    threads.into_iter().map(|t| t.join().unwrap())
}

#[test]
fn quitting_does_not_wait_for_the_network() {
    at_once([
        Request::CheckUpdate,
        Request::PrepareUpdate(release(), Arc::default()),
    ])
    .for_each(|(what, took, _)| assert!(took < SLOW / 2, "{what}: {took:?}"));
}

#[test]
fn quitting_waits_for_work_on_the_app_itself() {
    at_once([
        Request::InstallUpdate,
        Request::RelaunchUpdate,
        Request::CleanUpUpdate { staged_too: true },
    ])
    .for_each(|(what, _, done)| assert!(done, "{what} was cut off"));
}

fn release() -> Release {
    Release {
        version: "99.0.0".parse().unwrap(),
        platform: "macos-arm64".into(),
        file: "Datadam.zip".into(),
        size: 1,
        sha256: "0".repeat(64),
        notes: String::new(),
    }
}

#[tokio::test]
async fn update_jobs_run_one_after_the_other() {
    let installer = Arc::new(SlowCleanUp::default());
    let worker = Worker::new(Ports {
        installer: installer.clone(),
        ..ports()
    });
    let (_, prepared) = tokio::join!(
        worker.run(Request::CleanUpUpdate { staged_too: true }),
        worker.run(Request::PrepareUpdate(release(), Arc::default())),
    );
    assert!(
        matches!(prepared, Response::UpdatePrepared(Ok(()))),
        "{prepared:?}"
    );
    assert!(installer.staged().is_some(), "the download is still there");
}
