//! Quitting, and starting the new version after an update: both end this
//! Datadam, so they wait for what is still out.

use super::*;

/// How this Datadam is about to end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Leaving {
    Quit,
    /// Starting the new version; this one quits when that worked.
    Relaunch,
    /// All is closed for a quit; only the end is left.
    Exit,
}

impl App {
    /// Goes on with it now, or once nothing is out that has to finish first.
    pub(super) fn leave(&mut self, how: Leaving) -> Task<Message> {
        // Whoever quits does not get a new version started as well.
        if how == Leaving::Relaunch && self.quitting {
            return Task::none();
        }
        self.leaving = Some(how);
        self.go_on_leaving()
    }

    /// After each answer that leaving can wait for.
    pub(super) fn go_on_leaving(&mut self) -> Task<Message> {
        if self.saves_out > 0 {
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

    /// Disconnects everything and installs a version that waits, then exits.
    /// Nothing that fails here stops the quitting.
    fn close_and_exit(&mut self) -> Task<Message> {
        let install = self.finish_updates();
        let ids: Vec<ConnId> = self.conns.keys().copied().collect();
        let closing = ids
            .into_iter()
            .map(Request::Disconnect)
            .chain(install)
            .map(|req| Task::future(self.worker.run(req)).discard());
        Task::batch(closing).chain(Task::done(Message::Exit))
    }
}
