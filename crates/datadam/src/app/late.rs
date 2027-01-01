//! Which answers count. What a tab asks for gets a number, which comes back
//! with the answer. After a Disconnect, or when no connection comes, all that
//! was asked is given up: the answer can still come, but nobody waits for it.

use super::*;
use crate::ui::format::count;
use datadam_core::domain::RowEdit;
use datadam_core::domain::failure::MAYBE_NOT_DONE;
use datadam_core::error::DbError;
use datadam_core::usecase::stop::STOPPED;
use datadam_core::usecase::transaction::Transaction;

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
    /// A change of a row. The row editor or the question about a delete waits for
    /// that, and knows its number.
    Edit,
}

/// What is known when something is asked for, and goes with its answer.
#[derive(Debug, Clone)]
pub struct Sent {
    number: u64,
    wait: Wait,
    tab: TabId,
    conn: ConnId,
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

/// What to say of a change of a row that maybe was made: the title and the text.
pub(super) fn maybe_edited(deletes: bool, why: &str) -> (&'static str, String) {
    let (title, done, again) = match deletes {
        true => ("Maybe not deleted", "deleted", "delete"),
        false => ("Maybe not saved", "saved", "save"),
    };
    let text = format!(
        "It is not known whether the row was {done}. Refresh the table before you {again} it \
         again. ({why})"
    );
    (title, text)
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
        let number = match req {
            Request::ApplyEdit { number, .. } => *number,
            _ => self.next_number(),
        };
        if wait != Wait::Edit {
            self.waiting.insert((wait, tab), number);
        }
        Some(Sent {
            number,
            wait,
            tab,
            conn,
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

    /// All that the tabs of a connection wait for failed. Not a commit: its
    /// session is still there, or [`App::end_transactions_of`] came first.
    pub(super) fn give_up(&mut self, conn: ConnId) {
        let on_conn = |tab: &TabId| self.tabs.iter().any(|t| t.id == *tab && t.conn == conn);
        self.waiting
            .retain(|(wait, tab), _| *wait == Wait::Ending || !on_conn(tab));
        self.whole_exports.retain(|tab, _| !on_conn(tab));
    }

    /// Uses an answer when the tab still waits for it. From another one only
    /// what the user has to know is told: what became of a change.
    pub(super) fn answered(&mut self, sent: Sent, response: Response) -> Task<Message> {
        let waits = self.waiting.get(&(sent.wait, sent.tab)) == Some(&sent.number);
        if waits {
            self.waiting.remove(&(sent.wait, sent.tab));
        }
        let waited = waits && self.tab(sent.tab).is_some();
        match response {
            Response::EditDone {
                number,
                edit,
                result,
                ..
            } => {
                // Not after a load on a newer connection: that has it already, or
                // is from another server.
                let current = self.is_of_this_session(&sent);
                self.edit_done(&sent.label, sent.tab, number, &edit, result, current);
            }
            response if waited => return self.on_response(response),
            Response::QueryDone {
                sql,
                result,
                lost_session,
                in_transaction,
                ..
            } => {
                // The tab has no other session yet, so that one is gone.
                if lost_session && self.is_of_this_session(&sent) {
                    self.follow_transaction(sent.tab, &sql, false, true, in_transaction);
                }
                self.late_run(&sent, &sql, &result);
                self.worker.free(result);
            }
            Response::TransactionEnded { commit, result, .. } => {
                self.late_ending(&sent, commit, result);
            }
            Response::Exported { copy, result, .. } => {
                if copy.is_none() {
                    self.exports.ended();
                }
                self.late_export(&sent, result);
            }
            _ => {}
        }
        self.go_on_leaving()
    }

    /// Whether the sessions of its connection did not end since this was sent.
    fn is_of_this_session(&self, sent: &Sent) -> bool {
        let ended = self.sessions_ended.get(&sent.conn);
        ended.is_none_or(|last| sent.number > *last)
    }

    fn tell_late(&mut self, kind: ToastKind, title: &str, label: &str, what: &str) {
        self.log_cut(format!("[{label}] {title}: {what} {LATE}"));
        self.toast(kind, title, format!("{label}: {what} {LATE}"));
    }

    /// Its session was closed, and a transaction that was open with it.
    fn late_run(&mut self, sent: &Sent, sql: &Script, result: &Result<Results, Box<Failure>>) {
        if sent.reads || sql.only_reads(sent.server) {
            let how = match result {
                Ok(_) => "ended after all: its rows are not shown.".to_string(),
                Err(failure) => format!("failed: {}", sentence(&failure.summary())),
            };
            self.log_in(sent.tab, &format!("An earlier run {how} {LATE}"));
            return;
        }
        let (kind, title, what) = what_became(sent, sql, result);
        self.tell_late(kind, title, &sent.label, &what);
    }

    fn late_ending(&mut self, sent: &Sent, commit: bool, result: Result<(), EditError>) {
        let (title, failed, ending) = match commit {
            true => ("Committed", "Commit failed", "commit"),
            false => ("Rolled back", "Rollback failed", "rollback"),
        };
        let label = &sent.label;
        match result {
            Ok(()) => {
                let what = format!("An earlier {ending} was done after all.");
                self.tell_late(ToastKind::Success, title, label, &what);
            }
            Err(EditError::Failed(e)) => {
                let what = format!("An earlier {ending} failed: {}", sentence(&e));
                self.tell_late(ToastKind::Error, failed, label, &what);
            }
            Err(EditError::Unknown(e)) => {
                let (title, text) = maybe_committed(&e);
                let what = format!("An earlier {ending} had no answer. {text}");
                self.tell_late(ToastKind::Error, title, label, &what);
            }
        }
    }

    /// What asked for the change was closed, or was told that nobody knows.
    pub(super) fn late_edit(
        &mut self,
        label: &str,
        edit: &RowEdit,
        result: Result<u64, EditError>,
    ) {
        let what = edit.describe();
        let deletes = matches!(edit, RowEdit::Delete { .. });
        match result {
            Ok(_) => self.tell_late(ToastKind::Success, "Saved", label, &format!("{what}.")),
            Err(EditError::Failed(e)) => {
                let title = match deletes {
                    true => "Delete failed",
                    false => "Saving failed",
                };
                let what = format!("{what}. {}", sentence(&e));
                self.tell_late(ToastKind::Error, title, label, &what);
            }
            Err(EditError::Unknown(e)) => {
                let (title, text) = maybe_edited(deletes, &e);
                // "Added a row" is too much when that is not known.
                let what = match edit {
                    RowEdit::Insert { .. } => "A new row".into(),
                    RowEdit::Update { key, .. } | RowEdit::Delete { key, .. } => {
                        format!("Row {}", key.label())
                    }
                };
                self.tell_late(ToastKind::Error, title, label, &format!("{what}. {text}"));
            }
        }
    }

    /// One that was stopped was told already. Another was finishing then.
    fn late_export(&mut self, sent: &Sent, result: Result<Exported, DbError>) {
        let label = &sent.label;
        match result {
            Err(DbError::Other(e)) if e == STOPPED => {}
            Err(e) => {
                let what = sentence(&e.to_string());
                self.tell_late(ToastKind::Error, "Export failed", label, &what);
            }
            Ok(Exported {
                rows,
                path: Some(path),
                speed,
                ..
            }) => {
                self.log_export(rows, &path, &speed);
                let rows = count(rows, "row");
                let path = path.display();
                let body = format!("{label}: {rows} · {path}. {LATE}");
                self.toast(ToastKind::Success, "Exported", body);
            }
            Ok(Exported {
                rows,
                path: None,
                text,
                ..
            }) => {
                self.worker.free(text);
                let what = format!("{}.", count(rows, "row"));
                self.tell_late(ToastKind::Info, "Not on the clipboard", label, &what);
            }
        }
    }
}

/// What to say when the connection broke while the server had a commit to do.
pub(super) fn maybe_committed(why: &str) -> (&'static str, String) {
    let why = match why {
        "" => String::new(),
        why => format!(" ({why})"),
    };
    let text = format!(
        "It is not known whether the changes were committed. Look at the data before you make \
         them again.{why}"
    );
    ("Maybe not committed", text)
}

fn sentence(text: &str) -> String {
    format!("{}.", text.trim_end_matches('.'))
}

/// What became of a run that is not only reading and whose session is closed.
/// "Done" and "rolled back" only when that is certain.
fn what_became(
    sent: &Sent,
    sql: &Script,
    result: &Result<Results, Box<Failure>>,
) -> (ToastKind, &'static str, String) {
    let script = one_line(sql.text(), 60);
    let simple = sql.cannot_commit();
    // Only this session could commit it.
    let open = sent.tx.open || sent.began;
    let not_committed = open && !sql.may_have_committed(sent.server, open);
    // MySQL and MariaDB can have autocommit off, and tables without
    // transactions keep a part of what failed.
    let on_its_own = simple && !not_committed && sent.server.dialect() == Dialect::Postgres;
    match result {
        Ok(_) if not_committed => (
            ToastKind::Error,
            "An earlier run was rolled back",
            format!("{script}. {NOT_COMMITTED}"),
        ),
        Ok(results) => {
            let affected = count(results.affected, "row");
            let what = format!("{script}. {affected} affected.");
            match on_its_own {
                true => (ToastKind::Success, "An earlier run was done", what),
                false => (
                    ToastKind::Info,
                    "An earlier run ended",
                    format!("{what} {UNSURE}"),
                ),
            }
        }
        Err(failure) => {
            let title = match failure.no_answer && !not_committed {
                true => MAYBE_NOT_DONE,
                false => "An earlier run failed",
            };
            let kept = if not_committed {
                NOT_COMMITTED
            } else if on_its_own && !failure.no_answer {
                "Nothing of it was kept."
            } else {
                UNSURE
            };
            let said = sentence(&failure.said.to_string());
            (ToastKind::Error, title, format!("{script}. {said} {kept}"))
        }
    }
}
