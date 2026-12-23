//! Transactions of SQL tabs: the commit mode, Commit and Rollback, following
//! each run, and asking before something would roll back open transactions.
//! The rules themselves are in `datadam_core::usecase::transaction`.

use super::*;

impl App {
    /// SQL tabs with an open transaction that `what` would roll back.
    pub fn open_transactions(&self, what: PendingDiscard) -> Vec<TabId> {
        self.tabs
            .iter()
            .filter(|t| match what {
                PendingDiscard::CloseTab(id) => t.id == id,
                PendingDiscard::Disconnect(conn) => t.conn == conn,
                PendingDiscard::Quit => true,
            })
            .filter(|t| matches!(&t.kind, TabKind::Sql(s) if s.tx.open))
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
        self.animate(300);
        true
    }

    pub(super) fn discard_confirmed(&mut self) -> Task<Message> {
        match self.confirm_discard.take() {
            Some(PendingDiscard::CloseTab(id)) => self.close_tab(id),
            Some(PendingDiscard::Disconnect(id)) => self.send(Request::Disconnect(id)),
            Some(PendingDiscard::Quit) => return self.quit(),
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
        self.send(Request::EndTransaction { tab, commit });
        Task::none()
    }

    pub(super) fn transaction_ended(
        &mut self,
        tab: TabId,
        commit: bool,
        result: Result<(), String>,
    ) {
        let Some(t) = self.tab_mut(tab) else {
            return;
        };
        let title = t.title.clone();
        let TabKind::Sql(s) = &mut t.kind else {
            return;
        };
        s.ending = None;
        let verb = if commit { "Committed" } else { "Rolled back" };
        match result {
            Ok(()) => {
                s.tx.end();
                self.log(format!("[{title}] {verb}"));
                self.toast(ToastKind::Success, verb, title);
            }
            Err(e) => {
                let what = if commit {
                    "Commit failed"
                } else {
                    "Rollback failed"
                };
                self.log(format!("[{title}] {what}: {e}"));
                self.toast(ToastKind::Error, what, e);
            }
        }
    }

    /// Follows a finished run of a SQL tab in its transaction state.
    pub(super) fn follow_transaction(&mut self, tab: TabId, sql: &str, ok: bool, lost: bool) {
        let Some(t) = self.tab_mut(tab) else {
            return;
        };
        let title = t.title.clone();
        let TabKind::Sql(s) = &mut t.kind else {
            return;
        };
        let began = std::mem::take(&mut s.began);
        let was_open = s.tx.open || began;
        let notice = if lost {
            s.tx.end();
            None
        } else if ok {
            s.tx.after_run(began, sql)
        } else {
            s.tx.after_failed_run(began);
            None
        };
        if lost && was_open {
            self.log(format!(
                "[{title}] The connection was lost: the open transaction was rolled back"
            ));
            self.toast(
                ToastKind::Error,
                "Transaction rolled back",
                "The connection was lost; nothing of the open transaction was kept.",
            );
        }
        if let Some(TxNotice::ImplicitCommit { statement }) = notice {
            let statement = one_line(&statement, 60);
            self.log(format!(
                "[{title}] {statement} committed the open transaction"
            ));
            self.toast(
                ToastKind::Info,
                "Transaction committed",
                format!("{statement} commits implicitly, so the open transaction was committed."),
            );
        }
    }

    /// The connection's sessions are gone, and their transactions with them.
    pub(super) fn end_transactions_of(&mut self, conn: ConnId) {
        for t in self.tabs.iter_mut().filter(|t| t.conn == conn) {
            if let TabKind::Sql(s) = &mut t.kind {
                s.tx.end();
                s.began = false;
                s.ending = None;
            }
        }
    }
}
