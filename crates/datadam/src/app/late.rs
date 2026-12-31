//! Which answers count. What a tab asks for gets a number, which comes back
//! with the answer. After a Disconnect, or when no connection comes, all that
//! was asked is given up: the answer can still come, but nobody waits for it.

use super::*;
use crate::ui::format::thousands;
use datadam_core::domain::RowEdit;
use datadam_core::error::DbError;
use datadam_core::usecase::stop::STOPPED;
use std::ops::Range;

/// Goes with every notification about such an answer.
const LATE: &str = "The tab did not wait for this answer any more.";
const NOT_COMMITTED: &str = "Its transaction was not committed.";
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
                    self.late_edit(&sent, &edit, result);
                }
            }
            Response::QueryDone { sql, result, .. } if !(waited && there) => {
                self.late_run(&sent, &sql, result);
            }
            Response::TransactionEnded { commit, result, .. } if !(waited && there) => {
                self.late_ending(&sent, commit, result);
            }
            Response::Exported { result, .. } if !waited => self.late_export(&sent, result),
            _ if !waited => {}
            response => return self.on_response(response),
        }
        Task::none()
    }

    fn tell_late(&mut self, kind: ToastKind, title: &str, sent: &Sent, what: &str) {
        let label = &sent.label;
        self.log(format!("[{label}] {title}: {what} {LATE}"));
        self.toast(kind, title, format!("{label}: {what} {LATE}"));
    }

    /// Its session was closed, and a transaction that was open with it.
    fn late_run(&mut self, sent: &Sent, sql: &str, result: Result<Vec<ResultSet>, DbError>) {
        let reads = |r: Range<usize>| sql::can_read_again(sent.server, &sql[r]);
        let mut statements = sql::split_statements(sent.server.dialect(), sql).into_iter();
        if sent.reads || statements.all(reads) {
            if self.tab(sent.tab).is_some() {
                let label = &sent.label;
                self.log(format!("[{label}] The rows are not shown. {LATE}"));
            }
            return;
        }
        let (kind, title, what) = what_became(sent, sql, &result);
        self.tell_late(kind, title, sent, &what);
    }

    fn late_ending(&mut self, sent: &Sent, commit: bool, result: Result<(), EditError>) {
        let (done, failed) = match commit {
            true => ("Committed", "Commit failed"),
            false => ("Rolled back", "Rollback failed"),
        };
        match result {
            Ok(()) => self.tell_late(ToastKind::Success, done, sent, "An earlier transaction."),
            Err(EditError::Failed(e)) => {
                self.tell_late(ToastKind::Error, failed, sent, &sentence(&e));
            }
            Err(EditError::Unknown(e)) => {
                let what = format!("{NOT_KNOWN_COMMITTED} ({e})");
                self.tell_late(ToastKind::Error, "Maybe not committed", sent, &what);
            }
        }
    }

    fn late_edit(&mut self, sent: &Sent, edit: &RowEdit, result: Result<u64, EditError>) {
        let what = edit.describe();
        match result {
            Ok(_) => self.tell_late(ToastKind::Success, "Saved", sent, &format!("{what}.")),
            Err(e) => {
                // "Added a row" is too much when that is not known.
                let what = match (&e, edit) {
                    (EditError::Failed(_), _) => what,
                    (_, RowEdit::Insert { .. }) => "A new row".into(),
                    (_, RowEdit::Update { key, .. } | RowEdit::Delete { key, .. }) => {
                        format!("Row {}", key.label())
                    }
                };
                let (title, e) = edit_failed(matches!(edit, RowEdit::Delete { .. }), e);
                let what = format!("{what}. {}", sentence(&e));
                self.tell_late(ToastKind::Error, title, sent, &what);
            }
        }
    }

    /// One that was stopped was told already. Another was finishing then.
    fn late_export(&mut self, sent: &Sent, result: Result<Exported, DbError>) {
        match result {
            Err(DbError::Other(e)) if e == STOPPED => {}
            Err(e) => self.tell_late(
                ToastKind::Error,
                "Export failed",
                sent,
                &sentence(&e.to_string()),
            ),
            Ok(Exported { rows, path, .. }) => {
                let rows = thousands(rows);
                match path {
                    Some(path) => {
                        let what = format!("{rows} row(s) · {}.", path.display());
                        self.tell_late(ToastKind::Success, "Exported", sent, &what);
                    }
                    None => {
                        let what = format!("{rows} row(s).");
                        self.tell_late(ToastKind::Info, "Not on the clipboard", sent, &what);
                    }
                }
            }
        }
    }
}

fn sentence(text: &str) -> String {
    format!("{}.", text.trim_end_matches('.'))
}

/// What became of a run that is not only reading and whose session is closed.
/// "Done" and "rolled back" only when that is certain.
fn what_became(
    sent: &Sent,
    sql: &str,
    result: &Result<Vec<ResultSet>, DbError>,
) -> (ToastKind, &'static str, String) {
    let dialect = sent.server.dialect();
    let script = one_line(sql, 60);
    let simple = sql::cannot_commit(dialect, sql);
    // Only this session could commit it.
    let open = sent.tx.open || sent.began;
    let not_committed = open && !sql::may_have_committed(sent.server, sql, open);
    // MySQL and MariaDB can have autocommit off, and tables without
    // transactions keep a part of what failed.
    let on_its_own = simple && !not_committed && dialect == Dialect::Postgres;
    match result {
        Ok(_) if not_committed => (
            ToastKind::Error,
            "An earlier run was rolled back",
            format!("{script}. {NOT_COMMITTED}"),
        ),
        Ok(sets) => {
            let affected: u64 = sets.iter().map(|s| s.affected_rows).sum();
            let what = format!("{script}. {} row(s) affected.", thousands(affected));
            match on_its_own {
                true => (ToastKind::Success, "An earlier run was done", what),
                false => (
                    ToastKind::Info,
                    "An earlier run ended",
                    format!("{what} {UNSURE}"),
                ),
            }
        }
        Err(e) => {
            let lost = matches!(e, DbError::Unreachable(_));
            let title = match lost && !not_committed {
                true => MAYBE_NOT_DONE,
                false => "An earlier run failed",
            };
            let kept = if not_committed {
                NOT_COMMITTED
            } else if on_its_own && !lost {
                "Nothing of it was kept."
            } else {
                UNSURE
            };
            (
                ToastKind::Error,
                title,
                format!("{script}. {} {kept}", sentence(&e.to_string())),
            )
        }
    }
}
