//! Which answers count. What a tab asks for gets a number, which comes back
//! with the answer. When no connection comes, all that was asked over the last
//! one is given up: the answer can still come, but it is no longer waited for.

use super::*;
use crate::ui::format::thousands;
use datadam_core::domain::RowEdit;
use datadam_core::domain::sql::TxEffect;
use datadam_core::error::DbError;
use datadam_core::usecase::stop::STOPPED;

/// Goes with every notification about such an answer.
const LATE: &str = "The tab did not wait for this answer any more.";
const UNSURE: &str = "It can have been done, in whole or in part: look on the server.";

/// What a tab waits for: one of each at a time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Wait {
    /// A run, a load, more rows or an export.
    Rows,
    /// A commit or a rollback.
    Ending,
    Structure,
    Props,
    Count,
    /// The row in the row editor.
    Row,
    /// A change of a row.
    Edit,
}

/// What is known when something is asked for, and goes with its answer.
#[derive(Debug, Clone)]
pub struct Sent {
    number: u64,
    wait: Wait,
    tab: TabId,
    conn: ConnId,
    /// [`App::settings_number`] at that moment.
    settings: u64,
    /// The names of the tab or the table and of the connection: both can be
    /// gone, or be something else, by the time of the answer.
    label: String,
    server: DriverKind,
    /// The transaction that a run began in, or began.
    tx: Transaction,
    began: bool,
    /// It can only read: the rows of a table, or more rows of a query.
    reads: bool,
}

impl App {
    /// Gives a request of a tab its number: from now on the tab waits for the
    /// answer to this one.
    pub(super) fn number(&mut self, req: &Request) -> Option<Sent> {
        let (wait, conn, tab) = match req {
            Request::Execute { conn, tab, .. }
            | Request::ExportAll { conn, tab, .. }
            | Request::SelectTable { conn, tab, .. } => (Wait::Rows, *conn, *tab),
            Request::EndTransaction { tab, .. } => (Wait::Ending, self.tab(*tab)?.conn, *tab),
            Request::LoadStructure { conn, tab, .. } => (Wait::Structure, *conn, *tab),
            Request::TableProps { conn, tab, .. } => (Wait::Props, *conn, *tab),
            Request::CountRows { conn, tab, .. } => (Wait::Count, *conn, *tab),
            Request::FetchRow { conn, tab, .. } => (Wait::Row, *conn, *tab),
            Request::ApplyEdit { conn, tab, .. } => (Wait::Edit, *conn, *tab),
            _ => return None,
        };
        let label = match req {
            Request::ApplyEdit { conn, edit, .. } => self.edit_label(*conn, edit),
            _ => self.tab(tab).map_or(String::new(), |t| self.tab_label(t)),
        };
        let (tx, began) = match self.tab(tab).map(|t| &t.kind) {
            Some(TabKind::Sql(s)) => (s.tx.clone(), s.began),
            _ => Default::default(),
        };
        self.asked += 1;
        self.waiting.insert((wait, tab), self.asked);
        Some(Sent {
            number: self.asked,
            wait,
            tab,
            conn,
            settings: self.settings_number(conn),
            label,
            server: self.server(conn),
            tx,
            began,
            reads: matches!(
                req,
                Request::SelectTable { .. } | Request::Execute { again: true, .. }
            ),
        })
    }

    /// What this waited for is asked again, or not needed any more.
    pub(super) fn stop_waiting(&mut self, wait: Wait, tab: TabId) {
        self.waiting.remove(&(wait, tab));
    }

    /// All that the tabs of a connection wait for failed. Not a commit: its
    /// session is still there, or [`App::end_transactions_of`] came first.
    pub(super) fn give_up(&mut self, conn: ConnId) {
        let on_conn = |tab: &TabId| self.tabs.iter().any(|t| t.id == *tab && t.conn == conn);
        self.waiting
            .retain(|(wait, tab), _| *wait == Wait::Ending || !on_conn(tab));
        self.whole_copies.retain(|tab, _| !on_conn(tab));
        self.whole_exports.retain(|tab, _| !on_conn(tab));
    }

    /// Uses an answer when the tab still waits for it. From another one only
    /// what the user has to know is told: what became of a change.
    pub(super) fn answered(&mut self, sent: Sent, response: Response) -> Task<Message> {
        let key = (sent.wait, sent.tab);
        let waited = self.waiting.get(&key) == Some(&sent.number);
        if waited {
            self.waiting.remove(&key);
        }
        let there = self.tab(sent.tab).is_some();
        match response {
            Response::EditDone { edit, result, .. } => {
                if waited {
                    self.edit_done(&sent.label, sent.tab, &edit, result);
                } else {
                    self.late_edit(&sent.label, &edit, result);
                }
            }
            Response::QueryDone { sql, result, .. } if !(waited && there) => {
                self.late_run(&sent, &sql, result);
            }
            Response::TransactionEnded {
                commit,
                result,
                lost_session,
                ..
            } if !(waited && there) => {
                self.late_ending(&sent.label, commit, result, lost_session);
            }
            Response::Exported { result, .. } if !waited => self.late_export(&sent.label, result),
            // A data tab needs the structure of the server its rows are from.
            Response::Structure(tab, _)
                if self.data_tab(tab).is_some()
                    && sent.settings != self.settings_number(sent.conn) => {}
            _ if !waited => {}
            response => return self.on_response(response),
        }
        Task::none()
    }

    fn tell_late(&mut self, kind: ToastKind, title: &str, label: &str, what: &str) {
        self.log(format!("[{label}] {title}: {what} {LATE}"));
        self.toast(kind, title, format!("{label}: {what} {LATE}"));
    }

    /// Its session was closed, and a transaction that was open with it.
    fn late_run(&mut self, sent: &Sent, sql: &str, result: Result<Vec<ResultSet>, DbError>) {
        let dialect = sent.server.dialect();
        let statements: Vec<&str> = sql::split_statements(dialect, sql)
            .into_iter()
            .map(|range| &sql[range])
            .collect();
        let only_reads = |s: &&str| sql::can_read_again(sent.server, s);
        if sent.reads || statements.iter().all(only_reads) {
            if self.tab(sent.tab).is_some() {
                let label = &sent.label;
                self.log(format!("[{label}] The rows are not shown. {LATE}"));
            }
            return;
        }
        let mut tx = sent.tx.clone();
        tx.after_run(RunOutcome {
            dialect,
            began: sent.began,
            script: sql,
            ok: result.is_ok(),
            in_transaction: None,
        });
        let script = one_line(sql, 60);
        match result {
            Ok(_) if tx.open => {
                let what = format!("{script}. Its transaction was not committed.");
                let title = "An earlier run was rolled back";
                self.tell_late(ToastKind::Error, title, &sent.label, &what);
            }
            Ok(sets) => {
                let affected: u64 = sets.iter().map(|s| s.affected_rows).sum();
                let what = format!("{script}. {} row(s) affected.", thousands(affected));
                let title = "An earlier run was done";
                self.tell_late(ToastKind::Success, title, &sent.label, &what);
            }
            Err(e) => {
                let ends = |s: &&str| sql::transaction_effect(dialect, s) != TxEffect::None;
                let all_or_nothing = tx.open && !statements.iter().any(ends);
                let refused = statements.len() == 1 && !matches!(e, DbError::Unreachable(_));
                let what = if all_or_nothing || refused {
                    format!("{script}. {e}. Nothing of it was kept.")
                } else {
                    format!("{script}. {e}. {UNSURE}")
                };
                let title = "An earlier run failed";
                self.tell_late(ToastKind::Error, title, &sent.label, &what);
            }
        }
    }

    fn late_ending(&mut self, label: &str, commit: bool, result: Result<(), String>, lost: bool) {
        let (done, failed) = match commit {
            true => ("Committed", "Commit failed"),
            false => ("Rolled back", "Rollback failed"),
        };
        match result {
            Ok(()) => self.tell_late(ToastKind::Success, done, label, "An earlier transaction."),
            Err(e) if commit && lost => {
                self.tell_late(ToastKind::Error, failed, label, &format!("{e}. {UNSURE}"));
            }
            Err(e) => self.tell_late(ToastKind::Error, failed, label, &format!("{e}.")),
        }
    }

    fn late_edit(&mut self, label: &str, edit: &RowEdit, result: Result<u64, String>) {
        let what = edit.describe();
        match result {
            Ok(_) => self.tell_late(ToastKind::Success, "Saved", label, &format!("{what}.")),
            Err(e) => {
                let title = match edit {
                    RowEdit::Delete { .. } => "Delete failed",
                    _ => "Saving failed",
                };
                self.tell_late(ToastKind::Error, title, label, &format!("{what}. {e}."));
            }
        }
    }

    /// One that was stopped was told already. Another was finishing then.
    fn late_export(&mut self, label: &str, result: Result<Exported, DbError>) {
        match result {
            Err(DbError::Other(e)) if e == STOPPED => {}
            Err(e) => self.tell_late(ToastKind::Error, "Export failed", label, &format!("{e}.")),
            Ok(Exported { rows, path, .. }) => {
                let rows = thousands(rows);
                match path {
                    Some(path) => {
                        let what = format!("{rows} row(s) · {}.", path.display());
                        self.tell_late(ToastKind::Success, "Exported", label, &what);
                    }
                    None => {
                        let what = format!("{rows} row(s).");
                        self.tell_late(ToastKind::Info, "Not on the clipboard", label, &what);
                    }
                }
            }
        }
    }
}
