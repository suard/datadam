//! Transactions of SQL tabs: the commit mode, Commit and Rollback, following
//! each run, and asking before something would roll back open transactions.
//! The rules themselves are in `datadam_core::usecase::transaction`.

use super::late::maybe_committed;
use super::*;
use datadam_core::usecase::transaction::{CommitMode, RunOutcome, TxNotice};

/// Something that would close tabs or drop open transactions, waiting for an answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PendingDiscard {
    CloseTab(TabId),
    Disconnect(ConnId),
    /// Deleting the connection, which closes its tabs.
    Delete(ConnId),
    /// Saving the connection dialog, when the changes need a new session.
    Save(ConnId),
    Quit,
    /// Restarting into a new version.
    Restart,
}

impl App {
    /// SQL tabs with an open transaction that `what` would roll back.
    pub fn open_transactions(&self, what: PendingDiscard) -> Vec<TabId> {
        self.tabs
            .iter()
            .filter(|t| match what {
                PendingDiscard::CloseTab(id) => t.id == id,
                PendingDiscard::Disconnect(conn)
                | PendingDiscard::Delete(conn)
                | PendingDiscard::Save(conn) => t.conn == conn,
                PendingDiscard::Quit | PendingDiscard::Restart => true,
            })
            // A first write still running will open one too.
            .filter(
                |t| matches!(&t.kind, TabKind::Sql(s) if s.tx.open || (s.began && s.query.running)),
            )
            .map(|t| t.id)
            .collect()
    }

    /// The last question before `what`, when that would roll back an open
    /// transaction; returns whether it asked (and so must not go ahead yet). What
    /// comes before it is in `saved_queries/leaving.rs`.
    pub(super) fn ask_about_transactions(&mut self, what: PendingDiscard) -> bool {
        if self.open_transactions(what).is_empty() {
            return false;
        }
        self.confirm_discard = Some(what);
        self.questions_asked += 1;
        self.animate(300);
        true
    }

    pub(super) fn discard_confirmed(&mut self) -> Task<Message> {
        match self.confirm_discard.take() {
            Some(what) => self.close_what_was_asked(what),
            None => Task::none(),
        }
    }

    /// Goes ahead with it: all questions before it were answered.
    pub(super) fn close_what_was_asked(&mut self, what: PendingDiscard) -> Task<Message> {
        match what {
            PendingDiscard::CloseTab(id) => self.close_tab(id),
            PendingDiscard::Disconnect(id) => self.disconnect(id),
            PendingDiscard::Delete(id) => self.delete_connection(id),
            PendingDiscard::Save(_) => self.save_agreed(),
            PendingDiscard::Quit => return self.quit(),
            PendingDiscard::Restart => self.restart(),
        }
        Task::none()
    }

    pub(super) fn discard_cancelled(&mut self) -> Task<Message> {
        self.confirm_discard = None;
        Task::none()
    }

    pub(super) fn toggle_commit_mode(&mut self, tab: TabId) -> Task<Message> {
        if let Some(s) = self.sql_mut(tab)
            && !s.tx.open
            && !s.query.running
            && !s.is_analysing()
        {
            s.commit_mode = match s.commit_mode {
                CommitMode::Auto => CommitMode::Manual,
                CommitMode::Manual => CommitMode::Auto,
            };
        }
        Task::none()
    }

    pub(super) fn end_transaction(&mut self, tab: TabId, commit: bool) -> Task<Message> {
        let Some(s) = self.sql_mut(tab) else {
            return Task::none();
        };
        // What was asked to run before this belongs in the transaction.
        if !s.tx.open || s.query.running || s.is_analysing() || s.ending.is_some() {
            return Task::none();
        }
        s.ending = Some(commit);
        // Whoever commits no longer agrees to lose it in a restart.
        self.updates.agreed.retain(|agreed| *agreed != tab);
        self.send(Request::EndTransaction { tab, commit });
        Task::none()
    }

    pub(super) fn transaction_ended(
        &mut self,
        tab: TabId,
        commit: bool,
        result: Result<(), EditError>,
        in_transaction: Option<bool>,
        lost_session: bool,
    ) {
        let Some(label) = self.tab(tab).map(|t| self.tab_label(t)) else {
            return;
        };
        let moved = self.moved_by_loss(tab, lost_session);
        let Some(s) = self.sql_mut(tab) else {
            return;
        };
        s.ending = None;
        if lost_session {
            s.session_database = SessionDatabase::FromSettings;
        }
        let rolled_back = s.tx.after_end(result.is_ok(), in_transaction);
        self.reload_changed_names(tab);
        let verb = if commit { "Committed" } else { "Rolled back" };
        match result {
            Ok(()) => {
                self.log(format!("[{label}] {verb}"));
                self.toast(ToastKind::Success, verb, label);
            }
            Err(EditError::Unknown(e)) => self.maybe_not_committed(&label, &e, &moved),
            Err(EditError::Failed(e)) => {
                let what = if commit {
                    "Commit failed"
                } else {
                    "Rollback failed"
                };
                if rolled_back {
                    self.log(format!(
                        "[{label}] {what}: {e}; the server rolled back the transaction.{moved}"
                    ));
                    self.toast(
                        ToastKind::Error,
                        what,
                        format!("{label}: {e}. The server rolled back the transaction.{moved}"),
                    );
                } else {
                    self.log(format!("[{label}] {what}: {e}"));
                    self.toast(ToastKind::Error, what, format!("{label}: {e}"));
                }
            }
        }
    }

    /// The connection broke while the server had a commit to do.
    fn maybe_not_committed(&mut self, label: &str, why: &str, moved: &str) {
        let (what, body) = maybe_committed(why);
        let body = body + moved;
        self.log(format!("[{label}] {what}: {body}"));
        self.toast(ToastKind::Error, what, format!("{label}: {body}"));
    }

    /// Where the tab is when its session is `lost`, if that is not where it was. To put
    /// after another sentence, and to ask before the tab forgets where it was.
    fn moved_by_loss(&self, tab: TabId, lost: bool) -> String {
        let chosen = self.tab(tab).is_some_and(|t| match &t.kind {
            TabKind::Sql(s) => s.database.is_some(),
            _ => false,
        });
        let now = self.place_on_new_session(tab).filter(|_| lost && !chosen);
        now.map_or(String::new(), |now| format!(" The tab {now}."))
    }

    /// Whether the server can have kept something of the run that is going on in a
    /// tab, when its session ends now.
    pub(super) fn may_be_done(&self, tab: TabId, script: &Script) -> bool {
        self.tab(tab).is_some_and(|t| match &t.kind {
            TabKind::Sql(s) => script.may_have_committed(self.server(t.conn), s.tx.open || s.began),
            _ => false,
        })
    }

    /// Follows a finished run of a SQL tab in its transaction state: whether its
    /// session was lost, and whether a transaction is open on it.
    pub(super) fn follow_transaction(
        &mut self,
        tab: TabId,
        script: &Script,
        ok: bool,
        lost: bool,
        in_transaction: Option<bool>,
    ) {
        let maybe_done = lost && self.may_be_done(tab, script);
        let Some(t) = self.tab(tab) else {
            return;
        };
        let label = self.tab_label(t);
        let moved = self.moved_by_loss(tab, lost);
        let Some(s) = self.sql_mut(tab) else {
            return;
        };
        s.tables_changed |= script.changes_tables();
        let began = std::mem::take(&mut s.began);
        let was_open = s.tx.open || began;
        let notice = if lost {
            s.tx.end();
            s.session_database = SessionDatabase::FromSettings;
            None
        } else {
            s.tx.after_run(RunOutcome {
                began,
                script,
                ok,
                in_transaction,
            })
        };
        self.reload_changed_names(tab);
        // The connection broke, or something went wrong in Datadam.
        if maybe_done && was_open {
            self.maybe_not_committed(&label, "", &moved);
        } else if lost && was_open {
            self.log(format!(
                "[{label}] The session was closed: the open transaction was rolled back.{moved}"
            ));
            self.toast(
                ToastKind::Error,
                "Transaction rolled back",
                format!("{label}: Its session was closed; nothing of it was kept.{moved}"),
            );
        }
        match notice {
            Some(TxNotice::ImplicitCommit { statement }) => {
                let statement = one_line(&statement, 60);
                self.log(format!(
                    "[{label}] {statement} committed the open transaction"
                ));
                self.toast(
                    ToastKind::Info,
                    "Transaction committed",
                    format!("{label}: {statement} commits implicitly."),
                );
            }
            Some(TxNotice::RolledBack) => {
                self.log(format!(
                    "[{label}] A statement failed and the server rolled back the open transaction"
                ));
                self.toast(
                    ToastKind::Error,
                    "Transaction rolled back",
                    format!("{label}: A statement failed (a deadlock, for one)."),
                );
            }
            Some(TxNotice::Ended) => {
                self.log(format!("[{label}] The server ended the open transaction"));
                self.toast(
                    ToastKind::Info,
                    "Transaction ended",
                    format!("{label}: The server ended it (SET autocommit = 1 commits, for one)."),
                );
            }
            None => {}
        }
    }

    /// The connection's sessions are gone, and their transactions with them.
    pub(super) fn end_transactions_of(&mut self, conn: ConnId) {
        self.sessions_ended.insert(conn, self.last_number);
        let committing = |t: &&Tab| matches!(&t.kind, TabKind::Sql(s) if s.ending == Some(true));
        let tabs = self.tabs.iter().filter(|t| t.conn == conn);
        let told = |t: &Tab| (self.tab_label(t), self.moved_by_loss(t.id, true));
        let told: Vec<_> = tabs.filter(committing).map(told).collect();
        for (label, moved) in told {
            // A server that does not answer any more never says more.
            self.maybe_not_committed(&label, "", &moved);
        }
        for t in self.tabs.iter_mut().filter(|t| t.conn == conn) {
            self.waiting.remove(&(Wait::Ending, t.id));
            if let TabKind::Sql(s) = &mut t.kind {
                s.tx.end();
                s.began = false;
                s.ending = None;
                s.session_database = SessionDatabase::FromSettings;
            }
        }
    }
}
