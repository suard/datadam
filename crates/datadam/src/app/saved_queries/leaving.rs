//! What is asked about saved queries before something closes their tabs or
//! deletes their connection.
//!
//! All that closes tabs goes the same way, and each step only comes when the
//! one before it was answered:
//!
//! 1. the saved queries of a connection that is deleted: keep them or not;
//! 2. changes that are not saved: save them or not;
//! 3. open transactions, in `transactions.rs`;
//! 4. it happens: [`App::close_what_was_asked`].
//!
//! *Cancel* and a save that fails end it, with nothing closed or deleted.

use super::*;

/// The question that is open.
#[derive(Debug, PartialEq, Eq)]
pub enum LeaveQuestion {
    /// The connection to delete has this many saved queries.
    Keep { conn: ConnId, count: usize },
    /// These tabs have changes that are not saved.
    Unsaved {
        what: PendingDiscard,
        tabs: Vec<TabId>,
        /// Why what is in the tab can't be saved.
        refused: Option<String>,
    },
}

/// What was asked and answered on the way.
#[derive(Default)]
pub(super) struct BeforeClosing {
    pub(super) asked: Option<LeaveQuestion>,
    /// The list that says how many queries the connection to delete has.
    counting: Option<(u64, ConnId)>,
    /// The check of the SQL in the tab of the question.
    checking: Option<u64>,
    /// The queries of this connection go with it.
    delete_too: Option<ConnId>,
    /// What does not have to be saved.
    dropped: Vec<Dropped>,
    /// The tabs to save after the one that is being saved.
    to_save: Option<(PendingDiscard, Vec<TabId>)>,
}

/// A tab as it was when the user chose not to save it: what is typed later is
/// asked about again.
struct Dropped {
    tab: TabId,
    text: String,
    database: Option<String>,
}

fn database_of(s: &SqlTab) -> Option<String> {
    let default = s.saved.as_ref().and_then(|saved| saved.default.as_deref());
    s.query_database(default)
}

impl App {
    /// The first question before `what`. Returns whether there is one, so that it
    /// must not go ahead yet.
    pub(in crate::app) fn ask_before_discard(&mut self, what: PendingDiscard) -> bool {
        self.queries.leaving = BeforeClosing::default();
        self.ask_next(what)
    }

    /// The next question before `what`, if there is one left.
    pub(in crate::app) fn ask_next(&mut self, what: PendingDiscard) -> bool {
        // There is one question at a time.
        self.confirm_discard = None;
        self.queries.leaving.asked = None;
        self.ask_to_save(what) || self.ask_about_transactions(what)
    }

    fn go_on_with(&mut self, what: PendingDiscard) -> Task<Message> {
        if self.ask_next(what) {
            Task::none()
        } else {
            self.close_what_was_asked(what)
        }
    }

    /// Asks before a connection is deleted. Only the file knows its queries: another
    /// window can have saved some.
    pub(in crate::app) fn ask_to_delete(&mut self, conn: ConnId) {
        let number = self.next_number();
        self.queries.leaving = BeforeClosing {
            counting: Some((number, conn)),
            ..BeforeClosing::default()
        };
        self.send(Request::ListQueries { number });
    }

    /// The list came. Says whether it was asked for here.
    pub(super) fn queries_counted(
        &mut self,
        number: u64,
        result: &Result<Arc<Vec<SavedQuery>>, String>,
    ) -> bool {
        let asked = self.queries.leaving.counting.take_if(|(n, _)| *n == number);
        let Some((_, conn)) = asked else {
            return false;
        };
        // A click that was meant for another question must not land on this one.
        if self.config.get(conn).is_none() || self.modal_open() {
            return true;
        }
        let count = match result {
            Ok(queries) => queries.iter().filter(|query| query.conn == conn).count(),
            // They stay where they are, and the change for this connection says so.
            Err(_) => 0,
        };
        if count > 0 {
            self.show_leave_question(LeaveQuestion::Keep { conn, count });
        } else {
            let go_on = self.go_on_with(PendingDiscard::Delete(conn));
            self.tasks.push(go_on);
        }
        true
    }

    fn show_leave_question(&mut self, question: LeaveQuestion) {
        self.queries.leaving.asked = Some(question);
        self.questions_asked += 1;
        self.animate(300);
    }

    /// The tabs that `what` closes, and that have changes that are not saved.
    fn unsaved(&self, what: PendingDiscard) -> Vec<TabId> {
        let leaving = &self.queries.leaving;
        let closes = |t: &Tab| match what {
            PendingDiscard::CloseTab(id) => t.id == id,
            PendingDiscard::Delete(conn) => t.conn == conn,
            PendingDiscard::Quit | PendingDiscard::Restart => true,
            // These leave the tabs as they are.
            PendingDiscard::Disconnect(_) | PendingDiscard::Save(_) => false,
        };
        let asks = |t: &Tab| {
            let TabKind::Sql(s) = &t.kind else {
                return false;
            };
            let goes_too = || {
                let of = s.saved.as_ref().map(|saved| saved.conn);
                of.is_some() && of == leaving.delete_too
            };
            let dropped = || {
                let mut of_tab = leaving.dropped.iter().filter(|d| d.tab == t.id);
                of_tab.any(|d| d.text == s.history.text() && d.database == database_of(s))
            };
            s.has_unsaved_query() && !goes_too() && !dropped()
        };
        let tabs = self.tabs.iter().filter(|t| closes(t) && asks(t));
        tabs.map(|t| t.id).collect()
    }

    /// Whether `what` would lose a change that the user did not agree to lose.
    pub(in crate::app) fn has_unsaved_queries(&self, what: PendingDiscard) -> bool {
        !self.unsaved(what).is_empty()
    }

    fn ask_to_save(&mut self, what: PendingDiscard) -> bool {
        let tabs = self.unsaved(what);
        if tabs.is_empty() {
            return false;
        }
        self.queries.leaving.checking = None;
        let mut refused = None;
        if let PendingDiscard::CloseTab(tab) = what {
            match self.savable_text(tab) {
                Ok(text) => {
                    let number = self.next_number();
                    self.queries.leaving.checking = Some(number);
                    self.send(Request::CheckQuery {
                        number,
                        sql: Arc::new(text),
                        dialects: self.dialects_of(tab),
                    });
                }
                Err(problem) => refused = Some(sentence(&problem)),
            }
        }
        self.show_leave_question(LeaveQuestion::Unsaved {
            what,
            tabs,
            refused,
        });
        true
    }

    /// The SQL was read. Says whether that was asked for here.
    pub(super) fn leaving_checked(&mut self, number: u64, result: &Result<(), NotSavable>) -> bool {
        let leaving = &mut self.queries.leaving;
        if leaving.checking.take_if(|n| *n == number).is_none() {
            return false;
        }
        if let (Some(LeaveQuestion::Unsaved { refused, .. }), Err(problem)) =
            (&mut leaving.asked, result)
        {
            *refused = Some(sentence(problem));
        }
        true
    }

    /// The question before something closes, if one is open.
    pub fn leave_question(&self) -> Option<&LeaveQuestion> {
        self.queries.leaving.asked.as_ref()
    }

    /// Whether `what` waits for a question or a save.
    pub(crate) fn is_asked_before(&self, what: PendingDiscard) -> bool {
        let asks = |question: &LeaveQuestion| match question {
            LeaveQuestion::Keep { conn, .. } => what == PendingDiscard::Delete(*conn),
            LeaveQuestion::Unsaved { what: asked, .. } => what == *asked,
        };
        self.confirm_discard == Some(what)
            || self.leave_question().is_some_and(asks)
            || self.queries.saves_before(what)
    }

    pub(super) fn keep_queries(&mut self, keep: bool) -> Task<Message> {
        let leaving = &mut self.queries.leaving;
        let Some(LeaveQuestion::Keep { conn, .. }) = leaving.asked else {
            return Task::none();
        };
        leaving.delete_too = (!keep).then_some(conn);
        self.go_on_with(PendingDiscard::Delete(conn))
    }

    pub(super) fn dont_save(&mut self) -> Task<Message> {
        let asked = self.queries.leaving.asked.take();
        let Some(LeaveQuestion::Unsaved { what, tabs, .. }) = asked else {
            self.queries.leaving.asked = asked;
            return Task::none();
        };
        // Only those that the question named.
        for tab in tabs {
            if let Some(s) = self.sql_tab(tab) {
                let dropped = Dropped {
                    tab,
                    text: s.history.text().to_owned(),
                    database: database_of(s),
                };
                self.queries.leaving.dropped.push(dropped);
            }
        }
        self.go_on_with(what)
    }

    /// Saves the tabs of the question, one after the other. `as_new` only when it is
    /// about one.
    pub(super) fn save_before_leaving(&mut self, as_new: bool) -> Task<Message> {
        let can_save = |question: &mut LeaveQuestion| {
            matches!(question, LeaveQuestion::Unsaved { refused: None, .. })
        };
        let asked = self.queries.leaving.asked.take_if(can_save);
        let Some(LeaveQuestion::Unsaved { what, mut tabs, .. }) = asked else {
            return Task::none();
        };
        tabs.reverse();
        self.queries.leaving.to_save = Some((what, tabs));
        self.save_next(what, as_new)
    }

    fn save_next(&mut self, what: PendingDiscard, as_new: bool) -> Task<Message> {
        let to_save = self.queries.leaving.to_save.as_mut();
        let next = to_save.filter(|(w, _)| *w == what);
        let Some(tab) = next.and_then(|(_, tabs)| tabs.pop()) else {
            self.queries.leaving.to_save = None;
            // Asks again about what was typed during the save.
            return self.go_on_with(what);
        };
        self.save_query(tab, as_new, AfterSave::Close(what));
        if !self.queries.saves_before(what) {
            self.not_saved_before_leaving(tab);
        }
        Task::none()
    }

    /// A tab was saved on the way to `what`.
    pub(super) fn saved_before_leaving(&mut self, what: PendingDiscard) {
        // Something else was asked meanwhile, or the tab is closed already.
        let gone = matches!(what, PendingDiscard::CloseTab(tab) if self.tab(tab).is_none());
        if gone || self.leave_question().is_some() || self.confirm_discard.is_some() {
            return;
        }
        let go_on = self.save_next(what, false);
        self.tasks.push(go_on);
    }

    /// Nothing closes: the user sees which tab it is about, and why. A question
    /// that would be above that goes away.
    pub(super) fn not_saved_before_leaving(&mut self, tab: TabId) {
        self.give_up_leaving();
        self.stay();
        self.confirm_discard = None;
        self.queries.leaving = BeforeClosing::default();
        if self.tab(tab).is_some() && self.active_tab != Some(tab) {
            self.show_tab(tab);
        }
    }

    /// Escape or *Cancel*.
    pub(in crate::app) fn cancel_leaving(&mut self) -> bool {
        let asked = self.queries.leaving.asked.take().is_some();
        if asked {
            self.focus_below();
        }
        asked
    }

    /// The connection is deleted now: its queries go too, or show that it was
    /// deleted.
    pub(in crate::app) fn connection_deleted(&mut self, conn: ConnId, name: String) {
        let keep = self.queries.leaving.delete_too.take() != Some(conn);
        for t in &mut self.tabs {
            let TabKind::Sql(s) = &mut t.kind else {
                continue;
            };
            let of_it = |saved: &&mut SavedIn| saved.conn == conn;
            if let Some(saved) = s.saved.as_mut().filter(of_it) {
                saved.deleted = true;
                if !keep {
                    s.saved = None;
                    t.title = "SQL".into();
                }
            }
        }
        let change = QueryChange::ConnectionDeleted {
            conn,
            name: name.clone(),
            keep,
        };
        self.change_query(change, Vec::new(), Sending::Connection { name });
    }
}
