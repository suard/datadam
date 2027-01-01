//! Quitting, and starting the new version after an update: both end this
//! Datadam, so they wait for what is still out.

use super::*;

/// Why nothing starts any more.
pub(super) const ABOUT_TO_CLOSE: &str = "Datadam is about to close.";

/// How this Datadam is about to end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Leaving {
    Quit,
    /// Starting the new version; this one quits when that worked.
    Relaunch,
    /// All is closed for a quit; only the end is left.
    Exit,
}

/// The exports to a file that were asked for and not answered yet.
#[derive(Default)]
pub(super) struct ExportsOut {
    count: usize,
    /// The user does not want to wait for them: they were stopped.
    skipped: bool,
}

impl ExportsOut {
    /// One more.
    pub fn started(&mut self) {
        self.count += 1;
    }

    pub fn ended(&mut self) {
        self.count = self.count.saturating_sub(1);
    }

    /// Whether the user does not want to wait for them.
    pub fn skipped(&self) -> bool {
        self.skipped
    }

    fn hold_up(&self) -> bool {
        self.count > 0 && !self.skipped()
    }
}

impl App {
    /// Goes on with it now, or once nothing is out that has to finish first.
    pub(super) fn leave(&mut self, how: Leaving) -> Task<Message> {
        if self.quitting {
            // Whoever quits does not get a new version started as well.
            if how == Leaving::Relaunch {
                self.updates.relaunching = false;
                return Task::none();
            }
            if self.leaving == Some(Leaving::Relaunch) {
                self.updates.relaunching = false;
            }
        }
        self.forget_runs(None, ABOUT_TO_CLOSE);
        self.forget_loads(None, ABOUT_TO_CLOSE);
        self.leaving = Some(how);
        self.go_on_leaving()
    }

    /// After each answer that leaving can wait for.
    pub(super) fn go_on_leaving(&mut self) -> Task<Message> {
        if self.saves_out > 0 || self.exports.hold_up() {
            return Task::none();
        }
        // The user could go on typing during the wait.
        let what = match self.leaving {
            Some(Leaving::Quit) => Some(PendingDiscard::Quit),
            Some(Leaving::Relaunch) => Some(PendingDiscard::Restart),
            Some(Leaving::Exit) | None => None,
        };
        if let Some(what) = what.filter(|what| self.has_unsaved_queries(*what)) {
            self.give_up_leaving();
            self.stay();
            self.ask_next(what);
            return Task::none();
        }
        match self.leaving.take() {
            Some(Leaving::Quit) => self.close_and_exit(),
            Some(Leaving::Relaunch) => {
                self.send(Request::RelaunchUpdate);
                Task::none()
            }
            Some(Leaving::Exit) => self.exit(),
            None => Task::none(),
        }
    }

    /// Whether nothing should start any more that leaving would wait for, or
    /// that would reach a server. Also while the new version starts: when that
    /// worked this one quits.
    pub(super) fn is_leaving(&self) -> bool {
        self.quitting
            || self.leaving.is_some()
            || self.updates.relaunching
            || self.exports.skipped()
    }

    /// All is closing or closed, and nobody is asked anything any more. What is
    /// typed now could only be lost.
    pub(super) fn is_closing(&self) -> bool {
        self.quitting && self.leaving != Some(Leaving::Quit)
    }

    /// Whether leaving waits for an export: a layer above the window says so.
    pub fn finishing_export(&self) -> bool {
        self.leaving.is_some() && self.exports.hold_up()
    }

    /// Goes on with leaving without the exports. A save is still waited for.
    pub(super) fn quit_anyway(&mut self) -> Task<Message> {
        if !self.finishing_export() {
            return Task::none();
        }
        self.exports.skipped = true;
        self.stop_all_exports();
        self.go_on_leaving()
    }

    /// Datadam stays for now, with the error of an export or a save in view. What is
    /// closed already can't be given up.
    pub(super) fn give_up_leaving(&mut self) {
        match self.leaving {
            Some(Leaving::Quit) => self.quitting = false,
            Some(Leaving::Relaunch) => self.updates.relaunching = false,
            Some(Leaving::Exit) | None => return,
        }
        self.leaving = None;
    }

    /// The new version did not take over, so this one goes on: from now on it
    /// waits for exports again, unless it is quitting.
    pub(super) fn stay(&mut self) {
        if !self.quitting {
            self.exports.skipped = false;
        }
    }

    /// Disconnects everything and installs a version that waits, then exits.
    /// Nothing that fails here stops the quitting.
    fn close_and_exit(&mut self) -> Task<Message> {
        self.stop_all_exports();
        let install = self.finish_updates();
        let ids: Vec<ConnId> = self.conns.keys().copied().collect();
        let closing = ids
            .into_iter()
            .map(|conn| self.end_request(conn))
            .chain(install)
            .map(|req| Task::future(self.worker.run(req)).discard());
        Task::batch(closing).chain(Task::done(Message::Exit))
    }
}
