//! Updating Datadam itself: checking, the strip under the menu bar, and
//! restarting. The rules are in `datadam_core::usecase::update`.

use std::panic::{AssertUnwindSafe, catch_unwind};

use super::*;
use crate::version;
use crate::worker::update_panicked;
use datadam_core::domain::{Release, Version};
use datadam_core::error::UpdateError;
use datadam_core::ports::SettingsStore;
use datadam_core::usecase::update::{Job, Next, Say, StartStep, State, Updater, at_start};

#[derive(Debug, Clone)]
pub enum UpdateMessage {
    /// The app runs.
    Started,
    /// The app runs, but the staged version could not be installed.
    StartFailed(UpdateError),
    /// The new version was installed at the start but did not open, so this
    /// one goes on.
    NotRelaunched(Version, UpdateError),
    /// It is this late, in Unix seconds. Comes often while Datadam looks for
    /// new versions by itself.
    Time(u64),
    CheckNow,
    SetCheck(bool),
    SetAuto(bool),
    /// Update, and Try again.
    Update,
    Cancel,
    Restart,
    /// Later.
    Dismiss,
    /// What's new.
    ToggleNotes,
}

pub struct Updates {
    pub updater: Updater,
    /// The notes are unfolded.
    pub notes: bool,
    /// The new version is being started; this one quits when that worked.
    pub relaunching: bool,
    /// The check at the start follows once the clean-up is done.
    starting: bool,
    /// The new version runs, but this one was kept for a transaction: a
    /// restart only has to quit.
    relaunched: bool,
    /// The tabs whose open transaction the user agreed to lose in a restart,
    /// as long as nothing else runs in them.
    pub(super) agreed: Vec<TabId>,
    store: Arc<dyn SettingsStore>,
}

/// Installs a version that waits, before the window opens. Returns the first
/// message for the app, or `None` when the new version runs and this process
/// is done. Nothing that goes wrong here, not even a panic, may keep the
/// window from opening.
pub fn before_start(ports: &Ports) -> Option<UpdateMessage> {
    let installer = &*ports.installer;
    let settings = ports.settings.load();
    let step = caught(|| at_start(installer, &settings, version())).unwrap_or_else(|| {
        // As after any other failure: not again at every start.
        let _ = caught(|| installer.clean_up());
        StartStep::Failed(update_panicked())
    });
    match step {
        StartStep::Continue => Some(UpdateMessage::Started),
        StartStep::Failed(e) => Some(UpdateMessage::StartFailed(e)),
        StartStep::Relaunch(installed) => {
            match caught(|| installer.relaunch()).unwrap_or_else(|| Err(update_panicked())) {
                Ok(()) => None,
                Err(e) => Some(UpdateMessage::NotRelaunched(installed, e)),
            }
        }
    }
}

/// What `f` returns, or `None` when it panicked.
fn caught<T>(f: impl FnOnce() -> T) -> Option<T> {
    catch_unwind(AssertUnwindSafe(f)).ok()
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

impl Updates {
    pub(super) fn new(ports: &Ports) -> Self {
        let blocked = ports
            .releases
            .ready()
            .and_then(|()| ports.installer.ready());
        Self {
            updater: Updater::new(version(), blocked.err(), ports.settings.load()),
            notes: false,
            relaunching: false,
            relaunched: false,
            starting: false,
            agreed: Vec::new(),
            store: ports.settings.clone(),
        }
    }

    /// The version in the strip, while there is a choice to update to it.
    fn offered(&self) -> Option<Release> {
        match self.updater.state() {
            State::Available(release) => Some(release.clone()),
            _ => None,
        }
    }

    /// Tells the time while Datadam looks for new versions by itself. A timer
    /// stands still while the computer sleeps, so this one is short and the
    /// clock decides.
    pub(super) fn subscription(&self) -> Option<Subscription<Message>> {
        self.updater.checks_itself().then(|| {
            iced::time::every(Duration::from_secs(60))
                .map(|_| Message::Update(UpdateMessage::Time(unix_now())))
        })
    }

    /// Something runs in the background (the view follows it).
    pub(super) fn is_busy(&self) -> bool {
        self.relaunching
            || matches!(
                self.updater.state(),
                State::Checking { .. } | State::Preparing { .. } | State::Installing { .. }
            )
    }
}

impl App {
    pub(super) fn update_message(&mut self, message: UpdateMessage) -> Task<Message> {
        match message {
            UpdateMessage::Started => self.updates_started(),
            UpdateMessage::StartFailed(e) => {
                self.log(format!("Could not install the update: {}", e.details()));
                self.toast(
                    ToastKind::Error,
                    "Could not install the update",
                    e.to_string(),
                );
                self.updates_started();
            }
            // No clean-up and no check: the old version is only kept until
            // the new one has shown that it starts.
            UpdateMessage::NotRelaunched(installed, e) => {
                let updater = &self.updates.updater;
                self.updates.updater = Updater::not_relaunched(
                    updater.current(),
                    updater.blocked().cloned(),
                    updater.settings().clone(),
                    installed,
                    e,
                );
                self.log_failed_update();
            }
            UpdateMessage::Time(now) => self.check_when_due(now),
            UpdateMessage::CheckNow => {
                let next = self.updates.updater.check_now();
                self.follow_update(next);
            }
            UpdateMessage::SetCheck(on) => {
                let next = self.updates.updater.set_check(on);
                self.follow_update(next);
                self.check_when_due(unix_now());
            }
            UpdateMessage::SetAuto(on) => {
                let next = self.updates.updater.set_auto(on);
                self.follow_update(next);
            }
            UpdateMessage::Update => {
                self.updates.notes = false;
                let next = self.updates.updater.update();
                self.follow_update(next);
            }
            UpdateMessage::Cancel => self.updates.updater.cancel(),
            UpdateMessage::Restart if self.updates.relaunched => return self.request_quit(),
            UpdateMessage::Restart => {
                if !self.updates.relaunching && !self.ask_before_discard(PendingDiscard::Restart) {
                    self.restart();
                }
            }
            UpdateMessage::Dismiss => {
                self.updates.notes = false;
                self.updates.updater.dismiss();
            }
            UpdateMessage::ToggleNotes => self.updates.notes = !self.updates.notes,
        }
        Task::none()
    }

    /// This version has shown that it starts, so what the last update left
    /// behind can go. The check waits for that: both use the same folder.
    fn updates_started(&mut self) {
        if self.updates.updater.blocked().is_none() {
            self.updates.starting = true;
            self.send(Request::CleanUpUpdate { staged_too: false });
        } else {
            self.check_at_start();
        }
    }

    pub(super) fn update_cleaned_up(&mut self) {
        if std::mem::take(&mut self.updates.starting) {
            self.check_at_start();
        }
    }

    fn check_at_start(&mut self) {
        let next = self.updates.updater.started();
        self.follow_update(next);
    }

    fn check_when_due(&mut self, now: u64) {
        // The check at the start still comes, and quitting would wait for one.
        if self.updates.starting || self.quitting {
            return;
        }
        let next = self.updates.updater.time_passed(now);
        self.follow_update(next);
    }

    pub(super) fn update_checked(&mut self, result: Result<Release, UpdateError>) {
        let before = self.updates.offered();
        let next = self.updates.updater.checked(unix_now(), result);
        // A daily check often finds what someone is reading about already.
        if self.updates.offered() != before {
            self.updates.notes = false;
        }
        self.follow_update(next);
    }

    pub(super) fn update_prepared(&mut self, result: Result<(), UpdateError>) {
        let next = self.updates.updater.prepared(result);
        self.log_failed_update();
        self.follow_update(next);
    }

    pub(super) fn update_installed(&mut self, result: Result<Version, UpdateError>) {
        if let Ok(version) = &result {
            self.log(format!("Installed Datadam {version}"));
        }
        let next = self.updates.updater.installed(result);
        self.log_failed_update();
        if matches!(next.job, Some(Job::Relaunch)) && self.held_back(PendingDiscard::Restart) {
            return;
        }
        self.follow_update(next);
    }

    /// Whether a restart must wait for a transaction the user did not agree
    /// to lose: each step takes a moment, and they may have gone on working.
    /// Asks about it, unless another question is open: a click meant for that
    /// one must not land here. The strip still offers the restart.
    fn held_back(&mut self, what: PendingDiscard) -> bool {
        let agreed = &self.updates.agreed;
        let new = self
            .open_transactions(what)
            .iter()
            .any(|tab| !agreed.contains(tab));
        if new && self.confirm_discard.is_none() {
            self.ask_before_discard(what);
        }
        new
    }

    /// The new version runs: this one can go. Otherwise it stays as it is,
    /// with its connections and transactions.
    pub(super) fn update_relaunched(&mut self, result: Result<(), UpdateError>) -> Task<Message> {
        self.updates.relaunching = false;
        match result {
            Ok(()) => {
                self.updates.relaunched = true;
                if self.held_back(PendingDiscard::Quit) {
                    return Task::none();
                }
                self.quit()
            }
            Err(e) => {
                let next = self.updates.updater.relaunch_failed(e);
                self.log_failed_update();
                self.follow_update(next);
                Task::none()
            }
        }
    }

    /// Restarts into the new version, after the question about transactions.
    pub(super) fn restart(&mut self) {
        self.updates.agreed = self.open_transactions(PendingDiscard::Restart);
        let next = self.updates.updater.restart();
        self.follow_update(next);
    }

    /// What updating still has to do when the app quits.
    pub(super) fn finish_updates(&mut self) -> Option<Request> {
        // The app would wait for a running download.
        self.updates.updater.cancel();
        matches!(self.updates.updater.state(), State::Staged(_)).then_some(Request::InstallUpdate)
    }

    fn log_failed_update(&mut self) {
        if let State::Failed { error, .. } = self.updates.updater.state() {
            let line = format!("Updating failed: {}", error.details());
            self.log(line);
        }
    }

    fn follow_update(&mut self, next: Next) {
        if next.save
            && let Err(e) = self.updates.store.save(self.updates.updater.settings())
        {
            self.log(format!("Saving the settings failed: {e}"));
        }
        match next.say {
            Some(Say::UpToDate) => self.toast(
                ToastKind::Success,
                "Datadam is up to date",
                format!("You have the newest version, {}.", version()),
            ),
            Some(Say::CheckFailed(e)) => {
                self.log(format!("Could not check for updates: {}", e.details()));
                self.toast(
                    ToastKind::Error,
                    "Could not check for updates",
                    e.to_string(),
                );
            }
            Some(Say::Log(line)) => self.log(line),
            None => {}
        }
        match next.job {
            Some(Job::Check) => self.send(Request::CheckUpdate),
            Some(Job::Prepare(release, progress)) => {
                self.send(Request::PrepareUpdate(release, progress));
            }
            Some(Job::Install) => self.send(Request::InstallUpdate),
            Some(Job::Relaunch) if !self.updates.relaunching => {
                self.updates.relaunching = true;
                self.send(Request::RelaunchUpdate);
            }
            Some(Job::CleanUp) => self.send(Request::CleanUpUpdate { staged_too: true }),
            Some(Job::Relaunch) | None => {}
        }
    }
}
