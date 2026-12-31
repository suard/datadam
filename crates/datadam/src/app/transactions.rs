//! Transactions of SQL tabs: the commit mode, Commit and Rollback, following
//! each run, and asking before something would roll back open transactions.
//! The rules themselves are in `datadam_core::usecase::transaction`.

use super::*;

pub(super) const NOT_KNOWN_COMMITTED: &str = "It is not known whether the changes were \
     committed. Look at the data before you make them again.";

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

    /// Asks first when `what` would roll back an open transaction; returns
    /// whether it asked (and so must not go ahead yet).
    pub(super) fn ask_before_discard(&mut self, what: PendingDiscard) -> bool {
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
            Some(PendingDiscard::CloseTab(id)) => self.close_tab(id),
            Some(PendingDiscard::Disconnect(id)) => self.disconnect(id),
            Some(PendingDiscard::Delete(id)) => self.delete_connection(id),
            Some(PendingDiscard::Save(_)) => self.save_agreed(),
            Some(PendingDiscard::Quit) => return self.quit(),
            Some(PendingDiscard::Restart) => self.restart(),
            None => {}
        }
        Task::none()
    }

    pub(super) fn discard_cancelled(&mut self) -> Task<Message> {
        self.confirm_discard = None;
        Task::none()
    }

    pub(super) fn toggle_commit_mode(&mut self, tab: TabId) -> Task<Message> {
        if let Some(TabKind::Sql(s)) = self.tab_mut(tab).map(|t| &mut t.kind)
            && !s.tx.open
            && !s.query.running
        {
            s.commit_mode = match s.commit_mode {
                CommitMode::Auto => CommitMode::Manual,
                CommitMode::Manual => CommitMode::Auto,
            };
        }
        Task::none()
    }

    pub(super) fn end_transaction(&mut self, tab: TabId, commit: bool) -> Task<Message> {
        let Some(TabKind::Sql(s)) = self.tab_mut(tab).map(|t| &mut t.kind) else {
            return Task::none();
        };
        if !s.tx.open || s.query.running || s.ending.is_some() {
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
        let Some(t) = self.tab_mut(tab) else {
            return;
        };
        let TabKind::Sql(s) = &mut t.kind else {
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
            Err(EditError::Unknown(e)) => self.maybe_not_committed(&label, &format!(" ({e})")),
            Err(EditError::Failed(e)) => {
                let what = if commit {
                    "Commit failed"
                } else {
                    "Rollback failed"
                };
                if rolled_back {
                    self.log(format!(
                        "[{label}] {what}: {e}; the server rolled back the transaction"
                    ));
                    self.toast(
                        ToastKind::Error,
                        what,
                        format!("{label}: {e}. The server rolled back the transaction."),
                    );
                } else {
                    self.log(format!("[{label}] {what}: {e}"));
                    self.toast(ToastKind::Error, what, format!("{label}: {e}"));
                }
            }
        }
    }

    /// The connection broke while the server had a commit to do.
    fn maybe_not_committed(&mut self, label: &str, why: &str) {
        let what = "Maybe not committed";
        let body = format!("{NOT_KNOWN_COMMITTED}{why}");
        self.log(format!("[{label}] {what}: {body}"));
        self.toast(ToastKind::Error, what, format!("{label}: {body}"));
    }

    /// Whether the server can have kept something of the run that is going on in a
    /// tab, when its session ends now.
    pub(super) fn may_be_done(&self, tab: TabId, script: &str) -> bool {
        self.tab(tab).is_some_and(|t| match &t.kind {
            TabKind::Sql(s) => {
                sql::may_have_committed(self.server(t.conn), script, s.tx.open || s.began)
            }
            _ => false,
        })
    }

    /// Follows a finished run of a SQL tab in its transaction state.
    pub(super) fn follow_transaction(
        &mut self,
        tab: TabId,
        script: &str,
        ok: bool,
        lost: bool,
        in_transaction: Option<bool>,
    ) {
        let maybe_done = lost && self.may_be_done(tab, script);
        let Some(t) = self.tab(tab) else {
            return;
        };
        let (dialect, label) = (self.dialect(t.conn), self.tab_label(t));
        let Some(t) = self.tab_mut(tab) else {
            return;
        };
        let TabKind::Sql(s) = &mut t.kind else {
            return;
        };
        let began = std::mem::take(&mut s.began);
        let was_open = s.tx.open || began;
        let notice = if lost {
            s.tx.end();
            None
        } else {
            s.tx.after_run(RunOutcome {
                dialect,
                began,
                script,
                ok,
                in_transaction,
            })
        };
        s.tables_changed |= sql::changes_tables(dialect, script);
        self.reload_changed_names(tab);
        if maybe_done && was_open {
            self.maybe_not_committed(&label, "");
        } else if lost && was_open {
            self.log(format!(
                "[{label}] The connection was lost: the open transaction was rolled back"
            ));
            self.toast(
                ToastKind::Error,
                "Transaction rolled back",
                format!("{label}: The connection was lost; nothing of it was kept."),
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
        let committing = |t: &&Tab| matches!(&t.kind, TabKind::Sql(s) if s.ending == Some(true));
        let tabs = self.tabs.iter().filter(|t| t.conn == conn);
        let labels: Vec<_> = tabs.filter(committing).map(|t| self.tab_label(t)).collect();
        for label in labels {
            // A server that does not answer any more never says more.
            self.maybe_not_committed(&label, "");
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
