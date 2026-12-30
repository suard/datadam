//! When Datadam looks for a new version of itself, and what happens with it.
//! [`Updater`] decides; the app runs the [`Job`]s it hands out and comes back
//! with the results. [`prepare`] and [`at_start`] are the steps that need the
//! ports.

use std::sync::Arc;

use crate::domain::{Blocked, Progress, Release, UpdateSettings, Version};
use crate::error::UpdateError;
use crate::ports::{Installer, ReleaseSource};

const HOUR: u64 = 60 * 60;
/// How long Datadam waits with the next check after a server answered.
const DAY: u64 = 24 * HOUR;

#[derive(Clone, Debug)]
pub enum State {
    Idle,
    /// `asked`: the user wants to hear the outcome, whatever it is.
    Checking {
        asked: bool,
    },
    Available(Release),
    /// `asked`: the user pressed Update, so it installs right after.
    Preparing {
        release: Release,
        progress: Arc<Progress>,
        asked: bool,
    },
    /// Ready on disk; it installs on quit, at the start or with Restart.
    Staged(Release),
    Installing {
        release: Release,
        restart: bool,
    },
    /// The app on disk is this version; it runs after a restart.
    Installed(Version),
    /// With a release, updating to it failed and can be tried again. With
    /// `installed`, that version is on disk but did not start, which Restart
    /// tries again. It is one or the other.
    Failed {
        release: Option<Release>,
        installed: Option<Version>,
        error: UpdateError,
    },
}

/// Work for the app to run off the UI thread, and how it reports back.
#[derive(Clone, Debug)]
pub enum Job {
    /// [`ReleaseSource::latest`], then [`Updater::checked`].
    Check,
    /// [`prepare`], then [`Updater::prepared`].
    Prepare(Release, Arc<Progress>),
    /// [`Installer::install`], then [`Updater::installed`].
    Install,
    /// [`Installer::relaunch`], then quit, or [`Updater::relaunch_failed`].
    Relaunch,
    /// [`Installer::clean_up`]: what is staged is not wanted. No answer needed.
    CleanUp,
}

/// Something to tell the user outside the strip.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Say {
    UpToDate,
    /// The log gets a line too, with [`UpdateError::details`].
    CheckFailed(UpdateError),
    /// Only a line in the log.
    Log(String),
}

/// What the app does after a step.
#[derive(Clone, Debug, Default)]
pub struct Next {
    pub job: Option<Job>,
    pub say: Option<Say>,
    /// Write the settings.
    pub save: bool,
}

impl Next {
    fn job(job: Job) -> Self {
        Self {
            job: Some(job),
            ..Self::default()
        }
    }

    fn say(say: Say) -> Self {
        Self {
            say: Some(say),
            ..Self::default()
        }
    }
}

/// The state of updating, and the rules for what comes next. An answer that
/// does not belong to the current state is ignored.
#[derive(Debug)]
pub struct Updater {
    current: Version,
    blocked: Option<Blocked>,
    settings: UpdateSettings,
    state: State,
    dismissed: bool,
    recheck: Option<Recheck>,
    /// When a server last answered a check in this run, in Unix seconds.
    answered: Option<u64>,
    /// When a check last got no answer in this run.
    unanswered: Option<u64>,
}

/// A daily check that runs while [`Updater::state`] stays what it is, so that
/// what was found before is not lost when it fails.
#[derive(Debug)]
struct Recheck {
    /// The user chose Later in the meantime.
    later: bool,
}

impl Updater {
    /// `current` is the version that runs; `blocked` is why it can't update.
    pub fn new(current: Version, blocked: Option<Blocked>, settings: UpdateSettings) -> Self {
        Self {
            current,
            blocked,
            settings,
            state: State::Idle,
            dismissed: false,
            recheck: None,
            answered: None,
            unanswered: None,
        }
    }

    /// For a start at which `installed` was put on disk but could not be
    /// started, so that `current` goes on.
    pub fn not_relaunched(
        current: Version,
        blocked: Option<Blocked>,
        settings: UpdateSettings,
        installed: Version,
        error: UpdateError,
    ) -> Self {
        Self {
            state: State::Failed {
                release: None,
                installed: Some(installed),
                error,
            },
            ..Self::new(current, blocked, settings)
        }
    }

    pub fn state(&self) -> &State {
        &self.state
    }

    pub fn settings(&self) -> &UpdateSettings {
        &self.settings
    }

    pub fn blocked(&self) -> Option<&Blocked> {
        self.blocked.as_ref()
    }

    pub fn current(&self) -> Version {
        self.current
    }

    /// Whether the strip shows.
    pub fn notice(&self) -> bool {
        !self.dismissed && !matches!(self.state, State::Idle | State::Checking { .. })
    }

    /// Whether Datadam looks for a new version without being asked. If so, it
    /// wants to hear about [`Updater::time_passed`].
    pub fn checks_itself(&self) -> bool {
        self.settings.check_updates && self.may_check()
    }

    /// The app has started.
    pub fn started(&mut self) -> Next {
        if matches!(self.state, State::Idle) && self.checks_itself() {
            self.check(false)
        } else {
            Next::default()
        }
    }

    /// It is `now`, in Unix seconds: checks when the last answer is a day old,
    /// and not more than once an hour without an answer. To be called often,
    /// because a timer of a day would stand still while the computer sleeps.
    pub fn time_passed(&mut self, now: u64) -> Next {
        // A moment in the future means that the clock was set back.
        let past = |moment: Option<u64>, wait| {
            moment
                .and_then(|moment| now.checked_sub(moment))
                .is_none_or(|passed| passed >= wait)
        };
        let due = past(self.answered, DAY) && past(self.unanswered, HOUR);
        if !due || !self.checks_itself() || self.recheck.is_some() {
            Next::default()
        } else if matches!(self.state, State::Idle) {
            self.check(false)
        } else if self.may_recheck() {
            self.recheck = Some(Recheck { later: false });
            Next::job(Job::Check)
        } else {
            Next::default()
        }
    }

    /// The user asks for a check.
    pub fn check_now(&mut self) -> Next {
        if !self.may_check() {
            return Next::default();
        }
        match &mut self.state {
            State::Idle
            | State::Available(_)
            | State::Failed {
                installed: None, ..
            } => match self.recheck.take() {
                // One request is enough: its answer is now wanted.
                Some(_) => {
                    self.go(State::Checking { asked: true });
                    Next::default()
                }
                None => self.check(true),
            },
            // An automatic check still runs: its answer is now wanted.
            State::Checking { asked } => {
                *asked = true;
                Next::default()
            }
            State::Preparing { .. }
            | State::Staged(_)
            | State::Installing { .. }
            // A check could offer a version older than the one on disk.
            | State::Installed(_)
            | State::Failed {
                installed: Some(_), ..
            } => {
                self.dismissed = false;
                Next::default()
            }
        }
    }

    /// The answer to [`Job::Check`]. An older version is never offered.
    pub fn checked(&mut self, now: u64, r: Result<Release, UpdateError>) -> Next {
        let recheck = self.recheck.take();
        let asked = match self.state {
            State::Checking { asked } => asked,
            _ if recheck.is_some() => false,
            _ => return Next::default(),
        };
        if matches!(r, Err(UpdateError::Unreachable(_))) {
            self.unanswered = Some(now);
        } else {
            self.answered = Some(now);
        }
        if recheck.is_some() && !self.may_recheck() {
            // An update began in the meantime.
            return Next::default();
        }
        match r {
            Ok(release) if release.version > self.current => {
                let same =
                    matches!(&self.state, State::Available(r) if r.version == release.version);
                self.go(State::Available(release));
                self.dismissed = same && recheck.is_some_and(|r| r.later);
                if asked || self.settings.check_updates {
                    self.prepare_by_itself()
                } else {
                    // Turned off during the check.
                    Next::default()
                }
            }
            Ok(_) => {
                self.go(State::Idle);
                match asked {
                    true => Next::say(Say::UpToDate),
                    false => Next::default(),
                }
            }
            Err(e) => {
                if recheck.is_none() {
                    self.go(State::Idle);
                }
                Next::say(match asked {
                    true => Say::CheckFailed(e),
                    false => Say::Log(format!("Could not check for updates: {}", e.details())),
                })
            }
        }
    }

    /// The Update button, and Try again.
    pub fn update(&mut self) -> Next {
        match &self.state {
            State::Available(release)
            | State::Failed {
                release: Some(release),
                ..
            } => self.prepare(release.clone(), true),
            _ => Next::default(),
        }
    }

    /// Asks a running download to stop; [`Updater::prepared`] follows.
    pub fn cancel(&mut self) {
        if let State::Preparing { progress, .. } = &self.state {
            progress.cancel();
        }
    }

    /// The answer to [`Job::Prepare`].
    pub fn prepared(&mut self, r: Result<(), UpdateError>) -> Next {
        let State::Preparing {
            release,
            progress,
            asked,
        } = &self.state
        else {
            return Next::default();
        };
        let (release, asked) = (release.clone(), *asked);
        let cancelled = progress.is_cancelled();
        match r {
            // Whatever the answer is, a cancel is not a failure.
            r if cancelled => {
                self.go(State::Available(release));
                match r {
                    // It came just after the last step was done.
                    Ok(()) => Next::job(Job::CleanUp),
                    Err(_) => Next::default(),
                }
            }
            Err(UpdateError::AlreadyInstalled(version)) if version > self.current => {
                self.go(State::Installed(version));
                Next::default()
            }
            Ok(()) if asked => {
                self.go(State::Installing {
                    release,
                    restart: false,
                });
                Next::job(Job::Install)
            }
            Ok(()) if self.settings.auto_update => {
                self.go(State::Staged(release));
                Next::default()
            }
            // Automatic updating was turned off during the download.
            Ok(()) | Err(UpdateError::Cancelled) => {
                self.go(State::Available(release));
                Next::default()
            }
            Err(error) if asked => {
                self.go(State::Failed {
                    release: Some(release),
                    installed: None,
                    error,
                });
                Next::default()
            }
            Err(e) => {
                let line = format!(
                    "Could not prepare Datadam {}: {}",
                    release.version,
                    e.details()
                );
                self.go(State::Available(release));
                Next::say(Say::Log(line))
            }
        }
    }

    /// The answer to [`Job::Install`].
    pub fn installed(&mut self, r: Result<Version, UpdateError>) -> Next {
        let State::Installing { release, restart } = &self.state else {
            return Next::default();
        };
        let (release, restart) = (release.clone(), *restart);
        let r = match r {
            // Another Datadam was first: the outcome is the same.
            Err(UpdateError::AlreadyInstalled(version)) if version > self.current => Ok(version),
            r => r,
        };
        match r {
            Ok(version) => {
                self.go(State::Installed(version));
                if restart {
                    Next::job(Job::Relaunch)
                } else {
                    Next::default()
                }
            }
            Err(error) => {
                self.go(State::Failed {
                    release: Some(release),
                    installed: None,
                    error,
                });
                Next::default()
            }
        }
    }

    /// Restart now, after the question about open transactions.
    pub fn restart(&mut self) -> Next {
        match &self.state {
            State::Staged(release) => {
                let release = release.clone();
                self.go(State::Installing {
                    release,
                    restart: true,
                });
                Next::job(Job::Install)
            }
            State::Installed(_) => Next::job(Job::Relaunch),
            State::Failed {
                installed: Some(version),
                ..
            } => {
                self.go(State::Installed(*version));
                Next::job(Job::Relaunch)
            }
            _ => Next::default(),
        }
    }

    /// [`Job::Relaunch`] failed: this version keeps running.
    pub fn relaunch_failed(&mut self, e: UpdateError) -> Next {
        if let State::Installed(version) = self.state {
            self.go(State::Failed {
                release: None,
                installed: Some(version),
                error: e,
            });
        }
        Next::default()
    }

    /// Later: hides the strip until something changes, or until the next
    /// automatic check finds the same version.
    pub fn dismiss(&mut self) {
        self.dismissed = true;
        if let Some(recheck) = &mut self.recheck {
            recheck.later = true;
        }
    }

    pub fn set_check(&mut self, on: bool) -> Next {
        self.settings.check_updates = on;
        Next {
            save: true,
            ..Next::default()
        }
    }

    pub fn set_auto(&mut self, on: bool) -> Next {
        self.settings.auto_update = on;
        if !on && let State::Staged(release) = &self.state {
            self.go(State::Available(release.clone()));
        }
        Next {
            save: true,
            ..self.prepare_by_itself()
        }
    }

    fn may_check(&self) -> bool {
        self.blocked.as_ref().is_none_or(Blocked::allows_check)
    }

    /// Whether an automatic check may replace what was found before. It leaves
    /// a failed update alone while the strip shows it.
    fn may_recheck(&self) -> bool {
        match self.state {
            State::Available(_) => true,
            State::Failed {
                installed: None, ..
            } => self.dismissed,
            _ => false,
        }
    }

    fn go(&mut self, state: State) {
        self.state = state;
        self.dismissed = false;
    }

    fn check(&mut self, asked: bool) -> Next {
        self.go(State::Checking { asked });
        Next::job(Job::Check)
    }

    /// Starts on an available release when updating is automatic.
    fn prepare_by_itself(&mut self) -> Next {
        match &self.state {
            State::Available(release) if self.settings.auto_update => {
                self.prepare(release.clone(), false)
            }
            _ => Next::default(),
        }
    }

    fn prepare(&mut self, release: Release, asked: bool) -> Next {
        if self.blocked.is_some() {
            return Next::default();
        }
        let progress = Arc::new(Progress::default());
        self.go(State::Preparing {
            release: release.clone(),
            progress: progress.clone(),
            asked,
        });
        Next::job(Job::Prepare(release, progress))
    }
}

/// Downloads and stages a release. A version that is not newer than
/// `current` is refused before anything happens; after any other failure, a
/// panic too, nothing is left behind.
pub fn prepare(
    source: &dyn ReleaseSource,
    installer: &dyn Installer,
    current: Version,
    release: &Release,
    progress: &Progress,
) -> Result<(), UpdateError> {
    if release.version <= current {
        return Err(UpdateError::Untrusted(format!(
            "Version {} is not newer than {current}",
            release.version
        )));
    }
    let go_on = || match progress.is_cancelled() {
        true => Err(UpdateError::Cancelled),
        false => Ok(()),
    };
    // When this fails nothing was started, so there is nothing to clean up:
    // what is there can belong to another Datadam.
    let to = installer.begin(release)?;
    let unfinished = CleanUp(installer);
    source.fetch(release, &to, progress)?;
    go_on()?;
    installer.stage(release)?;
    go_on()?;
    std::mem::forget(unfinished);
    Ok(())
}

/// Cleans up when it is dropped, so also on a panic. That is then still on the
/// thread that began, which the installer may need to know its own update.
struct CleanUp<'a>(&'a dyn Installer);

impl Drop for CleanUp<'_> {
    fn drop(&mut self) {
        self.0.clean_up();
    }
}

/// What the app does before its window opens.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StartStep {
    Continue,
    /// This version is now on disk: start that one instead. When that fails,
    /// go on with [`Updater::not_relaunched`].
    Relaunch(Version),
    /// Go on with this version, and tell the user.
    Failed(UpdateError),
}

/// Installs a version that an earlier run left ready. This is what makes
/// automatic updating work when the app did not quit normally.
pub fn at_start(
    installer: &dyn Installer,
    settings: &UpdateSettings,
    current: Version,
) -> StartStep {
    let Some(staged) = installer.staged() else {
        return StartStep::Continue;
    };
    if staged <= current || !settings.auto_update {
        installer.clean_up();
        return StartStep::Continue;
    }
    match installer.install() {
        Ok(version) => StartStep::Relaunch(version),
        Err(UpdateError::AlreadyInstalled(version)) if version > current => {
            StartStep::Relaunch(version)
        }
        Err(UpdateError::Busy) => StartStep::Continue,
        Err(e) => {
            // Without this, a broken update would be tried at every start.
            installer.clean_up();
            StartStep::Failed(e)
        }
    }
}

#[cfg(test)]
mod tests {
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::path::Path;

    use super::*;
    use crate::testing::{FakeInstaller, FakeReleases, InstallerCall};

    const NOW: u64 = 1_800_000_000;

    fn version(text: &str) -> Version {
        text.parse().unwrap()
    }

    fn release(text: &str) -> Release {
        Release {
            version: version(text),
            platform: "macos-arm64".into(),
            file: format!("Datadam-{text}-macos-arm64.zip"),
            size: 1000,
            sha256: "0".repeat(64),
            notes: "Faster".into(),
        }
    }

    fn offline() -> UpdateError {
        UpdateError::Unreachable("dns".into())
    }

    fn broken() -> UpdateError {
        UpdateError::Install("ditto failed".into())
    }

    fn auto() -> UpdateSettings {
        UpdateSettings {
            auto_update: true,
            ..UpdateSettings::default()
        }
    }

    /// Version 0.9.0, not blocked.
    fn updater(settings: UpdateSettings) -> Updater {
        Updater::new(version("0.9.0"), None, settings)
    }

    fn blocked(why: Blocked, settings: UpdateSettings) -> Updater {
        Updater::new(version("0.9.0"), Some(why), settings)
    }

    /// 0.10.0 was found by a check at the start.
    fn available() -> Updater {
        let mut u = updater(UpdateSettings::default());
        u.started();
        u.checked(NOW, Ok(release("0.10.0")));
        assert!(matches!(u.state(), State::Available(_)));
        u
    }

    /// The user pressed Update.
    fn preparing() -> Updater {
        let mut u = available();
        u.update();
        u
    }

    /// Datadam is downloading 0.10.0 by itself.
    fn preparing_by_itself() -> Updater {
        let mut u = updater(auto());
        u.started();
        u.checked(NOW, Ok(release("0.10.0")));
        assert!(matches!(u.state(), State::Preparing { asked: false, .. }));
        u
    }

    fn staged() -> Updater {
        let mut u = preparing_by_itself();
        u.prepared(Ok(()));
        assert!(matches!(u.state(), State::Staged(_)));
        u
    }

    fn installed() -> Updater {
        let mut u = preparing();
        u.prepared(Ok(()));
        u.installed(Ok(version("0.10.0")));
        assert!(matches!(u.state(), State::Installed(_)));
        u
    }

    fn is_nothing(next: &Next) -> bool {
        next.job.is_none() && next.say.is_none() && !next.save
    }

    // started

    #[test]
    fn every_start_checks() {
        for settings in [UpdateSettings::default(), auto()] {
            // An earlier run had an answer just before.
            let mut earlier = updater(settings);
            earlier.started();
            earlier.checked(NOW, Ok(release("0.10.0")));
            let mut u = updater(earlier.settings().clone());
            assert!(checks(&u.started()));
        }
    }

    #[test]
    fn a_start_does_not_check_when_turned_off() {
        let mut u = updater(UpdateSettings {
            check_updates: false,
            ..auto()
        });
        assert!(is_nothing(&u.started()));
        assert!(matches!(u.state(), State::Idle));
    }

    #[test]
    fn only_a_copy_that_may_check_does() {
        for why in [Blocked::NoKey, Blocked::Platform, Blocked::NotBundled] {
            let mut u = blocked(why, UpdateSettings::default());
            assert!(is_nothing(&u.started()));
            assert!(is_nothing(&u.check_now()));
            assert!(matches!(u.state(), State::Idle));
        }
        for why in [Blocked::Translocated, Blocked::NotWritable("/x".into())] {
            let mut u = blocked(why, UpdateSettings::default());
            assert!(matches!(u.started().job, Some(Job::Check)));
        }
    }

    // check_now

    #[test]
    fn check_now_ignores_the_settings() {
        let mut u = updater(UpdateSettings {
            check_updates: false,
            ..UpdateSettings::default()
        });
        assert!(matches!(u.check_now().job, Some(Job::Check)));
        assert!(matches!(u.state(), State::Checking { asked: true }));
        assert!(!u.notice());
    }

    #[test]
    fn check_now_shows_the_strip_again_when_there_is_something_going_on() {
        let mut installing = preparing();
        installing.prepared(Ok(()));
        for mut u in [preparing(), installing, staged(), installed()] {
            u.dismiss();
            assert!(!u.notice());
            assert!(is_nothing(&u.check_now()));
            assert!(u.notice(), "{:?}", u.state());
        }
    }

    #[test]
    fn check_now_during_the_check_at_the_start_gives_an_answer() {
        let mut u = updater(UpdateSettings::default());
        u.started();
        assert!(u.check_now().job.is_none());
        let next = u.checked(NOW, Ok(release("0.9.0")));
        assert_eq!(next.say, Some(Say::UpToDate));
    }

    #[test]
    fn check_now_checks_again_after_a_find_or_a_failure() {
        let mut failed = preparing();
        failed.prepared(Err(broken()));
        for mut u in [available(), failed] {
            assert!(matches!(u.check_now().job, Some(Job::Check)));
        }
    }

    // checked

    #[test]
    fn a_newer_version_is_offered() {
        let mut u = updater(UpdateSettings::default());
        u.started();
        let next = u.checked(NOW, Ok(release("0.10.0")));
        assert!(next.job.is_none() && next.say.is_none());
        assert!(matches!(u.state(), State::Available(r) if r.version == version("0.10.0")));
        assert!(u.notice());
    }

    #[test]
    fn a_newer_version_is_prepared_when_updating_is_automatic() {
        let mut u = updater(auto());
        u.started();
        let next = u.checked(NOW, Ok(release("0.10.0")));
        assert!(matches!(next.job, Some(Job::Prepare(r, _)) if r == release("0.10.0")));
        assert!(matches!(u.state(), State::Preparing { asked: false, .. }));
    }

    #[test]
    fn a_blocked_copy_only_offers_a_newer_version() {
        let mut u = blocked(Blocked::Translocated, auto());
        u.started();
        assert!(u.checked(NOW, Ok(release("0.10.0"))).job.is_none());
        assert!(matches!(u.state(), State::Available(_)));
        assert!(is_nothing(&u.update()));
        assert!(u.set_auto(true).job.is_none());
        assert!(matches!(u.state(), State::Available(_)));
    }

    #[test]
    fn the_same_or_an_older_version_is_never_offered() {
        for text in ["0.9.0", "0.8.9"] {
            for settings in [UpdateSettings::default(), auto()] {
                let mut u = updater(settings.clone());
                u.started();
                let next = u.checked(NOW, Ok(release(text)));
                assert!(next.job.is_none() && next.say.is_none());
                assert!(matches!(u.state(), State::Idle));

                let mut u = updater(settings);
                u.check_now();
                let next = u.checked(NOW, Ok(release(text)));
                assert!(next.job.is_none());
                assert_eq!(next.say, Some(Say::UpToDate));
                assert!(matches!(u.state(), State::Idle));
            }
        }
    }

    #[test]
    fn a_failed_check_is_only_shown_when_asked() {
        let mut u = updater(UpdateSettings::default());
        u.started();
        let next = u.checked(NOW, Err(offline()));
        let Some(Say::Log(line)) = next.say else {
            panic!("no log line")
        };
        assert!(line.contains("dns"), "{line}");
        assert!(matches!(u.state(), State::Idle));

        u.check_now();
        let next = u.checked(NOW, Err(offline()));
        assert_eq!(next.say, Some(Say::CheckFailed(offline())));
        assert!(matches!(u.state(), State::Idle));
    }

    // time_passed

    fn checks(next: &Next) -> bool {
        matches!(next.job, Some(Job::Check))
    }

    /// Started at `NOW`, with this answer to the check.
    fn started_with(settings: UpdateSettings, answer: Result<Release, UpdateError>) -> Updater {
        let mut u = updater(settings);
        assert!(checks(&u.started()));
        u.checked(NOW, answer);
        u
    }

    #[test]
    fn it_checks_again_a_day_after_the_last_answer_of_a_server() {
        for answer in [
            Ok(release("0.10.0")),
            Ok(release("0.9.0")),
            Err(UpdateError::NoRelease),
            Err(UpdateError::Server("500".into())),
            Err(UpdateError::Untrusted("signature".into())),
        ] {
            let mut u = started_with(UpdateSettings::default(), answer);
            for early in [0, HOUR, DAY - 1] {
                assert!(is_nothing(&u.time_passed(NOW + early)), "{early}");
            }
            // The Mac slept for a while.
            let late = NOW + 3 * DAY;
            assert!(checks(&u.time_passed(late)));
            assert!(is_nothing(&u.time_passed(late + DAY)), "one at a time");
            u.checked(late, Ok(release("0.9.0")));
            assert!(is_nothing(&u.time_passed(late + DAY - 1)));
            assert!(checks(&u.time_passed(late + DAY)));
        }
    }

    #[test]
    fn a_check_the_user_asked_for_counts_for_the_day() {
        let mut u = started_with(UpdateSettings::default(), Ok(release("0.9.0")));
        u.check_now();
        u.checked(NOW + DAY - 1, Ok(release("0.9.0")));
        assert!(is_nothing(&u.time_passed(NOW + DAY)));
        // One that fails later does not make the next one come sooner.
        u.check_now();
        u.checked(NOW + DAY, Err(offline()));
        assert!(is_nothing(&u.time_passed(NOW + DAY + HOUR)));
        assert!(checks(&u.time_passed(NOW + 2 * DAY - 1)));
    }

    #[test]
    fn a_check_that_failed_is_repeated_after_an_hour() {
        let mut u = started_with(UpdateSettings::default(), Err(offline()));
        for hour in 1..4 {
            let now = NOW + hour * HOUR;
            assert!(is_nothing(&u.time_passed(now - 1)));
            assert!(checks(&u.time_passed(now)));
            let next = u.checked(now, Err(offline()));
            assert!(matches!(next.say, Some(Say::Log(_))), "only in the log");
        }
    }

    #[test]
    fn a_clock_that_was_set_back_does_not_stop_the_checks() {
        for answer in [Ok(release("0.9.0")), Err(offline())] {
            let mut u = started_with(UpdateSettings::default(), answer);
            assert!(checks(&u.time_passed(NOW - DAY)));
        }
    }

    #[test]
    fn it_does_not_check_by_itself_when_turned_off_or_blocked() {
        let off = UpdateSettings {
            check_updates: false,
            ..auto()
        };
        let mut all = vec![updater(off)];
        for why in [Blocked::NoKey, Blocked::Platform, Blocked::NotBundled] {
            all.push(blocked(why, UpdateSettings::default()));
        }
        for mut u in all {
            assert!(!u.checks_itself());
            assert!(is_nothing(&u.time_passed(NOW)));
        }
        assert!(updater(UpdateSettings::default()).checks_itself());
        assert!(blocked(Blocked::Translocated, auto()).checks_itself());
    }

    #[test]
    fn turning_checking_on_or_off_works_at_once() {
        let mut u = started_with(UpdateSettings::default(), Ok(release("0.9.0")));
        u.set_check(false);
        assert!(is_nothing(&u.time_passed(NOW + DAY)));
        u.set_check(true);
        assert!(is_nothing(&u.time_passed(NOW + DAY - 1)));
        assert!(checks(&u.time_passed(NOW + DAY)));

        // It was off at the start, so there was no check yet.
        let mut u = updater(UpdateSettings {
            check_updates: false,
            ..UpdateSettings::default()
        });
        u.started();
        u.set_check(true);
        assert!(checks(&u.time_passed(NOW + 1)));
    }

    #[test]
    fn turned_off_during_a_check_nothing_is_downloaded() {
        let mut first = updater(auto());
        first.started();
        let mut later = started_with(auto(), Ok(release("0.10.0")));
        later.prepared(Err(broken()));
        assert!(checks(&later.time_passed(NOW + DAY)));
        for mut u in [first, later] {
            u.set_check(false);
            assert!(u.checked(NOW + DAY, Ok(release("0.10.0"))).job.is_none());
            assert!(matches!(u.state(), State::Available(_)));
        }
    }

    #[test]
    fn the_daily_check_leaves_an_update_alone() {
        let mut installing = preparing();
        installing.prepared(Ok(()));
        let mut failed = preparing();
        failed.prepared(Err(broken()));
        let [in_this_run, at_the_start] = not_relaunched();
        for mut u in [
            preparing(),
            preparing_by_itself(),
            installing,
            staged(),
            installed(),
            failed,
            in_this_run,
            at_the_start,
        ] {
            assert!(is_nothing(&u.time_passed(NOW + DAY)), "{:?}", u.state());
            assert!(u.notice());
        }
    }

    #[test]
    fn a_version_on_offer_stays_during_the_daily_check() {
        let answers = [
            Err(offline()),
            Err(UpdateError::Server("500".into())),
            Ok(release("0.10.0")),
        ];
        for answer in answers {
            let mut u = available();
            assert!(checks(&u.time_passed(NOW + DAY)));
            assert!(u.notice());
            let next = u.checked(NOW + DAY, answer);
            assert!(next.job.is_none());
            assert!(matches!(u.state(), State::Available(r) if *r == release("0.10.0")));
            assert!(u.notice());
        }
        // A newer one takes its place.
        let mut u = available();
        u.time_passed(NOW + DAY);
        u.checked(NOW + DAY, Ok(release("0.11.0")));
        assert!(matches!(u.state(), State::Available(r) if *r == release("0.11.0")));
    }

    #[test]
    fn after_later_the_same_version_shows_again_with_the_next_daily_check() {
        let mut u = available();
        u.dismiss();
        assert!(is_nothing(&u.time_passed(NOW + DAY - 1)));
        assert!(checks(&u.time_passed(NOW + DAY)));
        assert!(!u.notice());
        u.checked(NOW + DAY, Err(offline()));
        assert!(!u.notice(), "a check that failed says nothing");
        let now = NOW + DAY + HOUR;
        assert!(checks(&u.time_passed(now)));
        u.checked(now, Ok(release("0.10.0")));
        assert!(u.notice());
    }

    #[test]
    fn later_during_the_daily_check_counts_for_that_version() {
        for (found, shows) in [("0.10.0", false), ("0.11.0", true)] {
            let mut u = available();
            u.time_passed(NOW + DAY);
            u.dismiss();
            u.checked(NOW + DAY, Ok(release(found)));
            assert_eq!(u.notice(), shows, "{found}");
        }
    }

    #[test]
    fn a_failed_update_the_user_put_away_does_not_stop_the_checks() {
        let mut u = preparing();
        u.prepared(Err(broken()));
        u.dismiss();
        assert!(checks(&u.time_passed(NOW + DAY)));
        u.checked(NOW + DAY, Err(offline()));
        assert!(matches!(u.state(), State::Failed { .. }) && !u.notice());
        assert!(checks(&u.time_passed(NOW + DAY + HOUR)));
        u.checked(NOW + DAY + HOUR, Ok(release("0.11.0")));
        assert!(matches!(u.state(), State::Available(r) if *r == release("0.11.0")));
    }

    #[test]
    fn updating_automatically_follows_the_daily_check() {
        let mut idle = started_with(auto(), Ok(release("0.9.0")));
        let mut offered = started_with(auto(), Ok(release("0.10.0")));
        offered.prepared(Err(broken()));
        for u in [&mut idle, &mut offered] {
            assert!(checks(&u.time_passed(NOW + DAY)));
            let next = u.checked(NOW + DAY, Ok(release("0.10.0")));
            assert!(matches!(next.job, Some(Job::Prepare(..))));
            assert!(matches!(u.state(), State::Preparing { asked: false, .. }));
        }
    }

    #[test]
    fn an_answer_does_not_touch_an_update_that_began_during_the_daily_check() {
        let mut u = available();
        u.time_passed(NOW + DAY);
        u.update();
        assert!(is_nothing(&u.checked(NOW + DAY, Ok(release("0.11.0")))));
        assert!(matches!(u.state(), State::Preparing { asked: true, .. }));
        // The answer still counts for the day.
        u.cancel();
        u.prepared(Err(UpdateError::Cancelled));
        assert!(is_nothing(&u.time_passed(NOW + 2 * DAY - 1)));

        let mut u = available();
        u.time_passed(NOW + DAY);
        u.update();
        u.prepared(Err(broken()));
        u.checked(NOW + DAY, Ok(release("0.11.0")));
        assert!(matches!(u.state(), State::Failed { .. }) && u.notice());
    }

    #[test]
    fn check_now_during_the_daily_check_asks_once_and_gets_an_answer() {
        let mut u = available();
        u.time_passed(NOW + DAY);
        assert!(u.check_now().job.is_none(), "one request is enough");
        let next = u.checked(NOW + DAY, Err(offline()));
        assert_eq!(next.say, Some(Say::CheckFailed(offline())));
    }

    // update, cancel and prepared

    #[test]
    fn one_click_downloads_and_installs() {
        let mut u = available();
        let next = u.update();
        assert!(matches!(next.job, Some(Job::Prepare(..))));
        assert!(matches!(u.state(), State::Preparing { asked: true, .. }));
        assert!(matches!(u.prepared(Ok(())).job, Some(Job::Install)));
        assert!(matches!(
            u.state(),
            State::Installing { restart: false, .. }
        ));
        assert!(is_nothing(&u.installed(Ok(version("0.10.0")))));
        assert!(matches!(u.state(), State::Installed(v) if *v == version("0.10.0")));
    }

    #[test]
    fn update_needs_a_release() {
        let mut idle = updater(UpdateSettings::default());
        for u in [&mut idle, &mut preparing(), &mut staged(), &mut installed()] {
            assert!(is_nothing(&u.update()), "{:?}", u.state());
        }
    }

    #[test]
    fn a_failed_update_can_be_tried_again() {
        let mut u = preparing();
        assert!(is_nothing(&u.prepared(Err(UpdateError::DiskFull))));
        assert!(matches!(
            u.state(),
            State::Failed {
                release: Some(_),
                installed: None,
                error: UpdateError::DiskFull
            }
        ));
        assert!(matches!(u.update().job, Some(Job::Prepare(..))));
        assert!(matches!(u.state(), State::Preparing { asked: true, .. }));
    }

    #[test]
    fn an_automatic_update_waits_for_the_quit() {
        let mut u = preparing_by_itself();
        assert!(is_nothing(&u.prepared(Ok(()))));
        assert!(matches!(u.state(), State::Staged(_)));
    }

    #[test]
    fn an_automatic_update_that_fails_is_offered_instead() {
        let mut u = preparing_by_itself();
        let next = u.prepared(Err(broken()));
        assert!(matches!(next.say, Some(Say::Log(line)) if line.contains("ditto failed")));
        assert!(next.job.is_none());
        assert!(matches!(u.state(), State::Available(_)));
    }

    #[test]
    fn a_cancelled_download_is_offered_again() {
        // The last answer is a download that was done just before Cancel: what
        // is staged must not install at the next start.
        for (answer, cleans) in [
            (Err(UpdateError::Cancelled), false),
            // A download that stalled only notices the cancel when it fails.
            (Err(offline()), false),
            (Ok(()), true),
        ] {
            for mut u in [preparing(), preparing_by_itself()] {
                let State::Preparing { progress, .. } = u.state() else {
                    panic!()
                };
                let progress = progress.clone();
                u.cancel();
                assert!(progress.is_cancelled());
                let next = u.prepared(answer.clone());
                assert_eq!(matches!(next.job, Some(Job::CleanUp)), cleans);
                assert_eq!(next.job.is_some(), cleans);
                assert!(next.say.is_none() && !next.save);
                assert!(matches!(u.state(), State::Available(_)));
            }
        }
    }

    // installed and restart

    #[test]
    fn a_restart_installs_what_is_staged_first() {
        let mut u = staged();
        assert!(matches!(u.restart().job, Some(Job::Install)));
        assert!(matches!(u.state(), State::Installing { restart: true, .. }));
        let next = u.installed(Ok(version("0.10.0")));
        assert!(matches!(next.job, Some(Job::Relaunch)));
        assert!(matches!(u.state(), State::Installed(_)));
    }

    #[test]
    fn a_restart_after_installing_only_relaunches() {
        assert!(matches!(installed().restart().job, Some(Job::Relaunch)));
    }

    #[test]
    fn a_restart_needs_a_new_version() {
        let mut idle = updater(UpdateSettings::default());
        for u in [&mut idle, &mut available(), &mut preparing()] {
            assert!(is_nothing(&u.restart()), "{:?}", u.state());
        }
    }

    #[test]
    fn a_failed_install_can_be_tried_again() {
        let mut u = staged();
        u.restart();
        assert!(is_nothing(&u.installed(Err(UpdateError::Busy))));
        assert!(matches!(
            u.state(),
            State::Failed {
                release: Some(_),
                installed: None,
                error: UpdateError::Busy
            }
        ));
        assert!(matches!(u.update().job, Some(Job::Prepare(..))));
    }

    #[test]
    fn a_version_that_another_datadam_installed_only_needs_a_restart() {
        let already = || Err(UpdateError::AlreadyInstalled(version("0.10.1")));
        let on_disk =
            |u: &Updater| matches!(u.state(), State::Installed(v) if *v == version("0.10.1"));
        // Found before the download, asked for and by itself.
        let mut by_itself = updater(auto());
        by_itself.check_now();
        by_itself.checked(NOW, Ok(release("0.10.0")));
        for mut u in [preparing(), by_itself] {
            assert!(is_nothing(&u.prepared(already())));
            assert!(on_disk(&u), "{:?}", u.state());
            assert!(u.notice());
            assert!(matches!(u.restart().job, Some(Job::Relaunch)));
        }
        // Found while installing: a restart that was asked for goes on.
        let mut u = staged();
        u.restart();
        assert!(matches!(
            u.installed(already().map(|()| version("0.10.1"))).job,
            Some(Job::Relaunch)
        ));
        assert!(on_disk(&u));
    }

    #[test]
    fn a_restart_is_no_use_when_the_app_on_disk_is_not_newer() {
        let mut u = staged();
        u.restart();
        let same = UpdateError::AlreadyInstalled(version("0.9.0"));
        assert!(is_nothing(&u.installed(Err(same))));
        assert!(matches!(
            u.state(),
            State::Failed {
                installed: None,
                ..
            }
        ));
    }

    #[test]
    fn a_failed_relaunch_is_shown() {
        let mut u = installed();
        u.restart();
        assert!(is_nothing(&u.relaunch_failed(broken())));
        assert!(matches!(
            u.state(),
            State::Failed { release: None, installed: Some(v), .. } if *v == version("0.10.0")
        ));
        assert!(u.notice());
    }

    /// 0.10.0 is on disk but did not start: in this run, and at the start.
    fn not_relaunched() -> [Updater; 2] {
        let mut u = installed();
        u.restart();
        u.relaunch_failed(broken());
        let at_start =
            Updater::not_relaunched(version("0.9.0"), None, auto(), version("0.10.0"), broken());
        [u, at_start]
    }

    #[test]
    fn nothing_replaces_an_installed_version_that_did_not_start() {
        for mut u in not_relaunched() {
            u.dismiss();
            assert!(is_nothing(&u.check_now()));
            assert!(u.notice(), "the strip shows again");
            assert!(is_nothing(&u.started()));
            for text in ["0.9.5", "0.10.0"] {
                assert!(is_nothing(&u.checked(NOW, Ok(release(text)))));
            }
            assert!(is_nothing(&u.update()));
            assert!(u.set_auto(true).job.is_none());
            assert!(matches!(
                u.state(),
                State::Failed { installed: Some(v), .. } if *v == version("0.10.0")
            ));
        }
    }

    #[test]
    fn an_installed_version_that_did_not_start_can_be_started_again() {
        for mut u in not_relaunched() {
            for _ in 0..2 {
                assert!(matches!(u.restart().job, Some(Job::Relaunch)));
                assert!(matches!(u.state(), State::Installed(v) if *v == version("0.10.0")));
                u.relaunch_failed(broken());
                assert!(matches!(
                    u.state(),
                    State::Failed {
                        installed: Some(_),
                        ..
                    }
                ));
            }
        }
    }

    #[test]
    fn an_answer_that_comes_out_of_turn_changes_nothing() {
        let mut u = available();
        assert!(is_nothing(&u.checked(NOW, Ok(release("0.8.0")))));
        assert!(is_nothing(&u.prepared(Ok(()))));
        assert!(is_nothing(&u.installed(Ok(version("0.10.0")))));
        assert!(is_nothing(&u.relaunch_failed(broken())));
        assert!(matches!(u.state(), State::Available(_)));
    }

    // settings and the strip

    #[test]
    fn turning_automatic_updating_on_starts_with_what_is_available() {
        let mut u = available();
        let next = u.set_auto(true);
        assert!(next.save);
        assert!(matches!(next.job, Some(Job::Prepare(..))));
        assert!(matches!(u.state(), State::Preparing { asked: false, .. }));
        assert!(u.settings().auto_update);
    }

    #[test]
    fn turning_automatic_updating_off_keeps_the_staged_version_from_installing() {
        let mut u = staged();
        let next = u.set_auto(false);
        assert!(next.save && next.job.is_none());
        assert!(matches!(u.state(), State::Available(_)));

        let mut u = preparing_by_itself();
        u.set_auto(false);
        assert!(u.prepared(Ok(())).job.is_none());
        assert!(matches!(u.state(), State::Available(_)));
    }

    #[test]
    fn the_two_settings_do_not_change_each_other() {
        let mut u = updater(UpdateSettings::default());
        let next = u.set_check(false);
        assert!(next.save && next.job.is_none());
        let next = u.set_auto(true);
        assert!(next.save && next.job.is_none());
        assert!(!u.settings().check_updates && u.settings().auto_update);
    }

    #[test]
    fn later_hides_the_strip_until_something_changes() {
        let mut u = preparing_by_itself();
        u.dismiss();
        assert!(!u.notice());
        u.prepared(Ok(()));
        assert!(u.notice());
    }

    // prepare

    fn run_prepare(
        source: &FakeReleases,
        installer: &FakeInstaller,
        text: &str,
        progress: &Progress,
    ) -> Result<(), UpdateError> {
        prepare(
            source,
            installer,
            version("0.9.0"),
            &release(text),
            progress,
        )
    }

    #[test]
    fn preparing_downloads_to_where_the_installer_says_and_stages() {
        let (source, installer) = (FakeReleases::default(), FakeInstaller::default());
        let progress = Progress::default();
        assert_eq!(
            run_prepare(&source, &installer, "0.10.0", &progress),
            Ok(())
        );
        assert_eq!(progress.done(), 1000);
        let fetched = source.fetched.lock().unwrap();
        assert_eq!(*fetched, [installer.begin(&release("0.10.0")).unwrap()]);
        assert_eq!(installer.staged(), Some(version("0.10.0")));
        let calls = installer.calls.lock().unwrap();
        assert_eq!(calls[..2], [InstallerCall::Begin, InstallerCall::Stage]);
    }

    #[test]
    fn a_version_that_is_not_newer_is_not_even_downloaded() {
        for text in ["0.9.0", "0.8.10"] {
            let (source, installer) = (FakeReleases::default(), FakeInstaller::default());
            let r = run_prepare(&source, &installer, text, &Progress::default());
            assert!(matches!(r, Err(UpdateError::Untrusted(_))), "{r:?}");
            assert!(source.fetched.lock().unwrap().is_empty());
            assert!(installer.calls.lock().unwrap().is_empty());
        }
    }

    #[test]
    fn a_failure_at_any_step_cleans_up() {
        use InstallerCall::{Begin, CleanUp, Stage};
        for (call, calls) in [
            // Nothing was started, and what is there can be another Datadam's.
            (Begin, vec![Begin]),
            (Stage, vec![Begin, Stage, CleanUp]),
        ] {
            let source = FakeReleases::default();
            let installer = FakeInstaller::failing(call, UpdateError::DiskFull);
            let r = run_prepare(&source, &installer, "0.10.0", &Progress::default());
            assert_eq!(r, Err(UpdateError::DiskFull));
            assert_eq!(*installer.calls.lock().unwrap(), calls);
        }

        let (source, installer) = (FakeReleases::default(), FakeInstaller::default());
        *source.fetch_error.lock().unwrap() = Some(offline());
        let r = run_prepare(&source, &installer, "0.10.0", &Progress::default());
        assert_eq!(r, Err(offline()));
        assert_eq!(*installer.calls.lock().unwrap(), [Begin, CleanUp]);
    }

    #[test]
    fn a_panic_cleans_up_too() {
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

        let installer = FakeInstaller::default();
        let new = release("0.10.0");
        let prepared = catch_unwind(AssertUnwindSafe(|| {
            prepare(
                &Broken,
                &installer,
                version("0.9.0"),
                &new,
                &Progress::default(),
            )
        }));
        assert!(prepared.is_err(), "the panic goes on");
        let calls = installer.calls.lock().unwrap();
        assert_eq!(*calls, [InstallerCall::Begin, InstallerCall::CleanUp]);
    }

    #[test]
    fn a_cancelled_download_is_not_staged() {
        let (source, installer) = (FakeReleases::default(), FakeInstaller::default());
        let progress = Progress::default();
        progress.cancel();
        let r = run_prepare(&source, &installer, "0.10.0", &progress);
        assert_eq!(r, Err(UpdateError::Cancelled));
        assert_eq!(installer.staged(), None);
        let calls = installer.calls.lock().unwrap();
        assert_eq!(*calls, [InstallerCall::Begin, InstallerCall::CleanUp]);
    }

    #[test]
    fn a_cancel_while_staging_leaves_nothing_staged() {
        let (source, installer) = (FakeReleases::default(), FakeInstaller::default());
        let progress = Arc::new(Progress::default());
        *installer.cancel_in_stage.lock().unwrap() = Some(progress.clone());
        let r = run_prepare(&source, &installer, "0.10.0", &progress);
        assert_eq!(r, Err(UpdateError::Cancelled));
        assert_eq!(installer.staged(), None);
    }

    // at_start

    fn with_staged(text: &str, failing: Option<UpdateError>) -> FakeInstaller {
        let installer = FakeInstaller::default();
        *installer.staged.lock().unwrap() = Some(version(text));
        *installer.failing.lock().unwrap() = failing.map(|e| (InstallerCall::Install, e));
        installer
    }

    fn start(
        installer: &FakeInstaller,
        settings: &UpdateSettings,
    ) -> (StartStep, Vec<InstallerCall>) {
        installer.calls.lock().unwrap().clear();
        let step = at_start(installer, settings, version("0.9.0"));
        (step, installer.calls.lock().unwrap().clone())
    }

    #[test]
    fn a_start_without_a_staged_version_goes_on() {
        let installer = FakeInstaller::default();
        assert_eq!(start(&installer, &auto()), (StartStep::Continue, vec![]));
    }

    #[test]
    fn a_start_installs_a_staged_version() {
        let installer = with_staged("0.10.0", None);
        let relaunch = StartStep::Relaunch(version("0.10.0"));
        let expected = (relaunch, vec![InstallerCall::Install]);
        assert_eq!(start(&installer, &auto()), expected);
    }

    #[test]
    fn a_start_removes_a_staged_version_that_is_not_newer_or_not_wanted() {
        for (text, settings) in [
            ("0.9.0", auto()),
            ("0.8.10", auto()),
            ("0.10.0", UpdateSettings::default()),
        ] {
            let installer = with_staged(text, None);
            let expected = (StartStep::Continue, vec![InstallerCall::CleanUp]);
            assert_eq!(start(&installer, &settings), expected);
        }
    }

    #[test]
    fn a_start_leaves_an_update_by_another_datadam_alone() {
        let installer = with_staged("0.10.0", Some(UpdateError::Busy));
        let expected = (StartStep::Continue, vec![InstallerCall::Install]);
        assert_eq!(start(&installer, &auto()), expected);
    }

    #[test]
    fn a_start_opens_a_newer_version_that_is_already_on_disk() {
        let already = UpdateError::AlreadyInstalled(version("0.10.1"));
        let installer = with_staged("0.10.0", Some(already));
        let relaunch = StartStep::Relaunch(version("0.10.1"));
        let expected = (relaunch, vec![InstallerCall::Install]);
        assert_eq!(start(&installer, &auto()), expected);
    }

    #[test]
    fn a_broken_staged_version_is_tried_only_once() {
        let installer = with_staged("0.10.0", Some(broken()));
        let expected = (
            StartStep::Failed(broken()),
            vec![InstallerCall::Install, InstallerCall::CleanUp],
        );
        assert_eq!(start(&installer, &auto()), expected);
        assert_eq!(start(&installer, &auto()), (StartStep::Continue, vec![]));
    }
}
