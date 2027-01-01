//! Queries that are saved under a name: saving what is in a tab. `finding` has the
//! window with all of them, and `opening` puts one in a tab.
//!
//! The rules are in `datadam_core::usecase::saved_queries`, and the worker reads
//! and changes the file. No text of a query goes to the log.

use super::*;
use crate::worker::ChangeFailed;
use datadam_core::domain::{
    MAX_QUERY_NAME, MAX_SAVED_SQL, NotSavable, QueryChange, QueryChanged, QueryHome, QueryId,
    QueryRefused, SavedQuery,
};
use datadam_core::error::QueryError;

mod finding;
mod finding_view;
mod leaving;
mod leaving_view;
mod opening;
mod view;
pub use finding::{FindMessage, FindStep, Finding};
pub(crate) use finding_view::finding;
pub use leaving::LeaveQuestion;
pub(crate) use leaving_view::leave_question;
pub(super) use opening::Loaded;
pub(crate) use view::{name_window, question};

#[derive(Debug, Clone)]
pub enum SavedQueryMessage {
    /// Saves the query of the tab in view, and asks for a name when it has none.
    Save,
    /// Saves it as another query.
    SaveAs,
    /// Opens the window to find one.
    Find,
    /// Something in that window.
    Finding(FindMessage),
    /// The name in the window that asks for it.
    Name(String),
    /// Saves under that name.
    SaveName,
    /// Goes ahead with a name that another query has.
    ReplaceName,
    /// Back to the name, or closes the window.
    CancelName,
    /// The answers to [`SaveQuestion`].
    Replace,
    SaveAsNew,
    CancelSave,
    /// The answers to [`LeaveQuestion`].
    KeepQueries,
    DeleteQueries,
    SaveAndClose,
    SaveNewAndClose,
    DontSave,
    CancelLeaving,
}

/// What goes on once a query is saved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AfterSave {
    Stay,
    /// Goes on with what closes the tab.
    Close(PendingDiscard),
}

/// All there is of them in [`App`].
#[derive(Default)]
pub struct SavedQueries {
    pub naming: Option<NameWindow>,
    pub question: Option<SaveQuestion>,
    pub finding: Option<Finding>,
    /// The tabs of which it is not known yet whether the database of their query is
    /// still there.
    unchecked: Vec<(TabId, String)>,
    /// The changes that were asked for and not answered yet.
    sent: HashMap<u64, Sending>,
    /// The questions before something closes.
    leaving: leaving::BeforeClosing,
}

impl SavedQueries {
    /// Whether one of their windows or questions is open.
    pub fn has_window(&self) -> bool {
        self.naming.is_some()
            || self.question.is_some()
            || self.finding.is_some()
            || self.leaving.asked.is_some()
    }

    /// Whether a save, or a question about one, comes before `what`.
    fn saves_before(&self, what: PendingDiscard) -> bool {
        let close = AfterSave::Close(what);
        let sent = self.sent.values().any(|sent| match sent {
            Sending::Tab { then, again, .. } => *then == close || *again == Some(close),
            _ => false,
        });
        sent || self.naming.as_ref().is_some_and(|n| n.then == close)
            || self.question.as_ref().is_some_and(|q| q.then == close)
    }
}

/// Asks under which name a tab is saved.
pub struct NameWindow {
    tab: TabId,
    pub name: String,
    pub home: QueryHome,
    sql: Arc<String>,
    /// The check of the SQL: only its answer counts.
    check: u64,
    /// Why the SQL cannot be saved.
    pub refused: Option<String>,
    /// Why the last attempt failed.
    pub problem: Option<String>,
    /// Another query has this name: it is asked whether that may go.
    pub taken: Option<QueryId>,
    /// The change that saves it, until its answer.
    saving: Option<u64>,
    then: AfterSave,
    pub opened: Instant,
}

impl NameWindow {
    pub fn is_saving(&self) -> bool {
        self.saving.is_some()
    }

    /// What is wrong with the name. Nothing of an empty one: that says itself.
    pub fn bad_name(&self) -> Option<String> {
        is_too_long(&self.name).then(|| format!("A name has at most {MAX_QUERY_NAME} characters."))
    }

    pub fn can_save(&self) -> bool {
        !self.is_saving() && self.refused.is_none() && is_name(&self.name)
    }
}

fn is_too_long(name: &str) -> bool {
    name.trim().chars().nth(MAX_QUERY_NAME).is_some()
}

fn is_name(name: &str) -> bool {
    !name.trim().is_empty() && !is_too_long(name)
}

/// The query of a tab is not what the tab knows of it.
pub struct SaveQuestion {
    pub tab: TabId,
    pub name: String,
    /// It was deleted, and not just changed.
    pub gone: bool,
    then: AfterSave,
    pub asked: Instant,
}

/// What was asked of the worker.
enum Sending {
    /// Saving a tab. With `again` it is saved once more after this.
    Tab {
        tab: TabId,
        name: String,
        new: bool,
        then: AfterSave,
        again: Option<AfterSave>,
        /// What was chosen in the tab then: see [`SavedIn::chosen`].
        chosen: Option<String>,
    },
    /// To this name.
    Rename(String),
    Delete(QueryId),
    /// The query with this name.
    Opened(String),
    /// The connection with this name was deleted.
    Connection {
        name: String,
    },
}

pub fn query_name_id() -> Id {
    Id::from("query-name")
}

impl App {
    pub(super) fn saved_query_message(&mut self, message: SavedQueryMessage) -> Task<Message> {
        match message {
            SavedQueryMessage::Save => self.save_active_query(false),
            SavedQueryMessage::SaveAs => self.save_active_query(true),
            SavedQueryMessage::Find => self.open_finding(),
            SavedQueryMessage::Finding(message) => self.find_message(message),
            SavedQueryMessage::Name(name) => {
                if let Some(naming) = self.queries.naming.as_mut().filter(|n| !n.is_saving()) {
                    naming.name = name;
                    naming.problem = None;
                }
            }
            SavedQueryMessage::SaveName => self.save_name(None),
            SavedQueryMessage::ReplaceName => {
                let taken = self.queries.naming.as_mut().and_then(|n| n.taken.take());
                if taken.is_some() {
                    self.save_name(taken);
                }
            }
            SavedQueryMessage::CancelName => self.leave_name_window(),
            SavedQueryMessage::Replace => {
                // One that is gone can't be replaced.
                let asked = self.queries.question.take_if(|q| !q.gone);
                if let Some(asked) = asked {
                    self.update_query(asked.tab, true, asked.then);
                    self.focus_below();
                }
            }
            SavedQueryMessage::SaveAsNew => {
                if let Some(asked) = self.queries.question.take() {
                    self.save_query(asked.tab, true, asked.then);
                }
            }
            SavedQueryMessage::CancelSave => self.cancel_save(),
            SavedQueryMessage::KeepQueries => return self.keep_queries(true),
            SavedQueryMessage::DeleteQueries => return self.keep_queries(false),
            SavedQueryMessage::SaveAndClose => return self.save_before_leaving(false),
            SavedQueryMessage::SaveNewAndClose => return self.save_before_leaving(true),
            SavedQueryMessage::DontSave => return self.dont_save(),
            SavedQueryMessage::CancelLeaving => {
                self.cancel_leaving();
            }
        }
        Task::none()
    }

    /// Whether one of their windows is open.
    pub(super) fn saved_query_window(&self) -> bool {
        self.queries.naming.is_some()
            || self.queries.question.is_some()
            || self.queries.finding.is_some()
    }

    /// Escape: closes their window on top. Says whether there was one.
    pub(super) fn escape_saved_queries(&mut self) -> bool {
        if self.queries.question.is_some() {
            self.cancel_save();
        } else if self.queries.naming.is_some() {
            self.leave_name_window();
        } else if self.queries.finding.is_some() {
            self.leave_finding();
        } else {
            return false;
        }
        true
    }

    fn save_active_query(&mut self, as_new: bool) {
        if self.modal_open() || self.is_leaving() {
            return;
        }
        self.fk_peek = None;
        if let Some(tab) = self.active_tab {
            self.save_query(tab, as_new, AfterSave::Stay);
        }
    }

    /// Saves the whole text of an SQL tab, in the query that it has. Without one,
    /// or `as_new`, this first asks for a name.
    pub(super) fn save_query(&mut self, tab: TabId, as_new: bool, then: AfterSave) {
        let Some(s) = self.sql_tab(tab) else {
            return;
        };
        if as_new || s.saved.is_none() {
            self.ask_query_name(tab, then);
        } else {
            self.update_query(tab, false, then);
        }
    }

    fn sql_tab(&self, tab: TabId) -> Option<&SqlTab> {
        match &self.tab(tab)?.kind {
            TabKind::Sql(s) => Some(s),
            _ => None,
        }
    }

    /// The text to save. A larger one is not even copied: that takes long.
    fn savable_text(&self, tab: TabId) -> Result<String, NotSavable> {
        let text = self.sql_tab(tab).map_or("", |s| s.history.text());
        if text.len() > MAX_SAVED_SQL {
            Err(NotSavable::TooLarge)
        } else if text.trim().is_empty() {
            Err(NotSavable::Empty)
        } else {
            Ok(text.to_owned())
        }
    }

    fn text_to_save(&mut self, tab: TabId) -> Option<String> {
        self.savable_text(tab)
            .map_err(|e| self.toast(ToastKind::Error, "Query not saved", sentence(&e)))
            .ok()
    }

    /// The dialects in which the SQL of a tab with a saved query may only read: that
    /// of the tab, and that of a query which stays on another connection.
    fn dialects_of(&self, tab: TabId) -> Vec<Dialect> {
        let conn = self.tab(tab).and_then(|t| self.config.get(t.conn));
        let mut dialects: Vec<_> = conn.map(|c| c.driver.dialect()).into_iter().collect();
        let saved = self.sql_tab(tab).and_then(|s| s.saved.as_ref());
        // One that lost its connection gets that of the tab.
        if let Some(saved) = saved.filter(|saved| saved.elsewhere && !saved.deleted)
            && !dialects.contains(&saved.driver.dialect())
        {
            dialects.push(saved.driver.dialect());
        }
        dialects
    }

    /// Where a query of this tab belongs.
    fn home_of(&self, tab: TabId) -> Option<QueryHome> {
        let conn = self.tab(tab)?.conn;
        let config = self.config.get(conn)?;
        let default = config.default_schema();
        Some(QueryHome {
            conn,
            conn_name: config.display_name(),
            driver: config.driver,
            database: self.sql_tab(tab)?.query_database(default.as_deref()),
        })
    }

    fn ask_query_name(&mut self, tab: TabId, then: AfterSave) {
        let Some(home) = self.home_of(tab) else {
            return;
        };
        let Some(text) = self.text_to_save(tab) else {
            return;
        };
        let saved = self.sql_tab(tab).and_then(|s| s.saved.as_ref());
        let name = saved.map(|saved| saved.name.clone()).unwrap_or_default();
        let sql = Arc::new(text);
        let check = self.next_number();
        self.send(Request::CheckQuery {
            number: check,
            sql: sql.clone(),
            dialects: vec![home.driver.dialect()],
        });
        self.queries.naming = Some(NameWindow {
            tab,
            name,
            home,
            sql,
            check,
            refused: None,
            problem: None,
            taken: None,
            saving: None,
            then,
            opened: self.motion.now,
        });
        self.questions_asked += 1;
        self.animate(300);
        self.focus_query_name();
    }

    /// With all of it selected, so that typing replaces it.
    fn focus_query_name(&mut self) {
        let focus = operation::focus(query_name_id());
        self.tasks
            .push(focus.chain(operation::select_all(query_name_id())));
    }

    pub(super) fn query_checked(&mut self, number: u64, result: Result<(), NotSavable>) {
        if self.leaving_checked(number, &result) {
            return;
        }
        if let Some(naming) = self.queries.naming.as_mut().filter(|n| n.check == number) {
            naming.refused = result.err().map(|e| sentence(&e));
        }
    }

    /// `replace`: the other query with this name, which may go.
    fn save_name(&mut self, replace: Option<QueryId>) {
        let Some(naming) = self.queries.naming.as_ref().filter(|n| n.can_save()) else {
            return;
        };
        let (tab, name) = (naming.tab, naming.name.trim().to_owned());
        let change = QueryChange::Add {
            name: name.clone(),
            home: naming.home.clone(),
            sql: naming.sql.as_ref().clone(),
            replace,
        };
        let sending = Sending::Tab {
            tab,
            name,
            new: true,
            then: naming.then,
            again: None,
            chosen: self.sql_tab(tab).and_then(|s| s.database.clone()),
        };
        // The worker adds the dialect of its connection, which is that of the tab.
        let number = self.change_query(change, Vec::new(), sending);
        if let Some(naming) = &mut self.queries.naming {
            naming.saving = Some(number);
            naming.problem = None;
        }
    }

    fn leave_name_window(&mut self) {
        let Some(naming) = self.queries.naming.as_mut().filter(|n| !n.is_saving()) else {
            return;
        };
        if naming.taken.take().is_some() {
            self.focus_query_name();
            return;
        }
        self.queries.naming = None;
        self.focus_below();
    }

    fn cancel_save(&mut self) {
        self.queries.question = None;
        self.focus_below();
    }

    /// Saves the query that a tab has. With `anyway` it replaces what was changed
    /// elsewhere.
    fn update_query(&mut self, tab: TabId, anyway: bool, then: AfterSave) {
        let on_its_way = self.queries.sent.values_mut().find_map(|sent| match sent {
            Sending::Tab { tab: t, again, .. } if *t == tab => Some(again),
            _ => None,
        });
        // Its answer says what the next save may replace.
        if let Some(again) = on_its_way {
            *again = Some(then);
            return;
        }
        let Some(text) = self.text_to_save(tab) else {
            return;
        };
        let (Some(mut home), Some(s)) = (self.home_of(tab), self.sql_tab(tab)) else {
            return;
        };
        let Some(saved) = &s.saved else {
            return;
        };
        // Its connection is gone: now it gets this one.
        let mut moves = saved.deleted || (!saved.elsewhere && s.moved(saved));
        // Its connection is for another kind of server now.
        if !moves && !saved.elsewhere && saved.driver != home.driver {
            moves = true;
            // A database of another kind of server means nothing here.
            if saved.driver.dialect() == home.driver.dialect() {
                home.database.clone_from(&saved.database);
            }
        }
        let check = self.dialects_of(tab);
        let sending = Sending::Tab {
            tab,
            name: saved.name.clone(),
            new: false,
            then,
            again: None,
            chosen: s.database.clone(),
        };
        let change = QueryChange::Update {
            id: saved.id,
            seen: (!anyway).then_some(saved.change),
            sql: text,
            home: moves.then_some(home),
        };
        self.change_query(change, check, sending);
    }

    /// Has the worker make a change. Quitting waits until that is done.
    fn change_query(&mut self, change: QueryChange, check: Vec<Dialect>, sending: Sending) -> u64 {
        self.saves_out += 1;
        let number = self.next_number();
        self.queries.sent.insert(number, sending);
        self.send(Request::ChangeQuery {
            number,
            change,
            check,
        });
        number
    }

    pub(super) fn query_changed(
        &mut self,
        number: u64,
        result: Result<QueryChanged, ChangeFailed>,
    ) {
        self.saves_out = self.saves_out.saturating_sub(1);
        if let Ok(QueryChanged {
            set_aside: Some(kept),
            ..
        }) = &result
        {
            self.log(format!(
                "The saved queries that could not be read are kept as {kept}"
            ));
            self.toast(
                ToastKind::Error,
                "Your saved queries could not be read",
                format!("The old file is kept as {kept}"),
            );
        }
        match self.queries.sent.remove(&number) {
            Some(Sending::Tab {
                tab,
                name,
                new,
                then,
                again,
                chosen,
            }) => {
                let then = match again {
                    Some(close @ AfterSave::Close(_)) => close,
                    _ => then,
                };
                match result.map(|changed| changed.query) {
                    Ok(Some(query)) => {
                        self.tab_saved(tab, new, query, chosen);
                        if new {
                            self.close_name_window(number);
                        }
                        self.go_on_after_save(tab, then, again.is_some());
                    }
                    Ok(None) => {}
                    Err(e) => self.save_failed(number, tab, &name, then, &e),
                }
            }
            Some(Sending::Rename(name)) => {
                self.query_renamed(number, &name, result.map(|changed| changed.query));
            }
            Some(Sending::Delete(id)) => {
                self.query_deleted(id, result.map(|changed| changed.query));
            }
            Some(Sending::Opened(name)) => {
                // Only its place in the list: no reason to disturb the user.
                if let Err(e) = result {
                    self.log(format!("When {name} was opened is not saved: {e}"));
                }
            }
            Some(Sending::Connection { name }) => {
                if let Err(e) = result {
                    let why = format!("The saved queries of {name} stay as they are: {e}");
                    self.log(why.clone());
                    self.toast(ToastKind::Error, "Saved queries not changed", why);
                }
            }
            None => {}
        }
    }

    fn close_name_window(&mut self, number: u64) {
        let of_this = |n: &mut NameWindow| n.saving == Some(number);
        if self.queries.naming.take_if(of_this).is_some() {
            self.focus_below();
        }
    }

    /// The tab has this query now, as it is on the disk. What was typed meanwhile
    /// is not.
    fn tab_saved(&mut self, tab: TabId, new: bool, query: SavedQuery, chosen: Option<String>) {
        self.log(format!("Saved query {} saved", query.name));
        self.toast(ToastKind::Success, "Query saved", query.name.clone());
        let Some(conn) = self.tab(tab).map(|t| t.conn) else {
            return;
        };
        let default = self.config.get(conn).and_then(|c| c.default_schema());
        let Some(t) = self.tab_mut(tab) else {
            return;
        };
        let TabKind::Sql(s) = &mut t.kind else {
            return;
        };
        // It can have been deleted in the list while this was under way, or have
        // become another query.
        if new || s.saved.as_ref().is_some_and(|saved| saved.id == query.id) {
            t.title.clone_from(&query.name);
            s.saved = Some(SavedIn::new(query, conn, chosen, default));
        }
    }

    fn go_on_after_save(&mut self, tab: TabId, then: AfterSave, again: bool) {
        if again && self.sql_tab(tab).is_some_and(SqlTab::has_unsaved_query) {
            self.update_query(tab, false, then);
            return;
        }
        match then {
            AfterSave::Stay => {}
            AfterSave::Close(what) => self.saved_before_leaving(what),
        }
    }

    fn save_failed(
        &mut self,
        number: u64,
        tab: TabId,
        name: &str,
        then: AfterSave,
        error: &ChangeFailed,
    ) {
        self.log(format!("Saved query {name} not saved: {}", reason(error)));
        let named = self.queries.naming.as_ref();
        let named = named.is_some_and(|n| n.saving == Some(number));
        if matches!(then, AfterSave::Close(_)) || self.leaving.is_some() || named {
            self.not_saved_before_leaving(tab);
        }
        let refused = match error {
            ChangeFailed::Store(QueryError::Refused(refused)) => Some(refused),
            _ => None,
        };
        let of_this = |n: &&mut NameWindow| n.saving == Some(number);
        if let Some(naming) = self.queries.naming.as_mut().filter(of_this) {
            naming.saving = None;
            match (error, refused) {
                (ChangeFailed::NotSavable(e), _) => naming.refused = Some(sentence(e)),
                (_, Some(QueryRefused::NameTaken(id))) => {
                    naming.taken = Some(*id);
                    self.questions_asked += 1;
                }
                _ => naming.problem = Some(format!("Not saved: {error}")),
            }
            return;
        }
        let Some(saved) = self.sql_tab(tab).and_then(|s| s.saved.as_ref()) else {
            self.toast(ToastKind::Error, "Query not saved", error.to_string());
            return;
        };
        let gone = match refused {
            Some(QueryRefused::ChangedElsewhere) => Some(false),
            Some(QueryRefused::Gone) => Some(true),
            _ => None,
        };
        // Another window has the keyboard: the dot stays, and the next save asks.
        if self.modal_open() {
            self.toast(ToastKind::Error, "Query not saved", error.to_string());
        } else if let Some(gone) = gone {
            self.queries.question = Some(SaveQuestion {
                tab,
                name: saved.name.clone(),
                gone,
                then,
                asked: self.motion.now,
            });
            self.questions_asked += 1;
            self.animate(300);
        } else if let Some(QueryRefused::NameTaken(_)) = refused {
            // It moves to this connection, where the name is taken.
            self.ask_query_name(tab, then);
            if let Some(naming) = &mut self.queries.naming {
                naming.problem = Some(format!("{error}."));
            }
        } else {
            self.toast(ToastKind::Error, "Query not saved", error.to_string());
        }
    }

    /// The keyboard goes back to where it was before a window opened.
    fn focus_below(&mut self) {
        if !self.modal_open() {
            self.focus_below_prompt();
        }
    }
}

impl SavedIn {
    /// For a tab on `conn` with this in it. `chosen` and `default`: see the fields.
    fn new(
        query: SavedQuery,
        conn: ConnId,
        chosen: Option<String>,
        default: Option<String>,
    ) -> Self {
        Self {
            id: query.id,
            name: query.name,
            conn: query.conn,
            driver: query.driver,
            change: query.change,
            text: query.sql,
            database: query.database,
            elsewhere: query.conn != conn,
            deleted: query.conn_deleted,
            chosen,
            default,
        }
    }
}

fn sentence(problem: &NotSavable) -> String {
    match problem {
        NotSavable::Writes { .. } => problem.to_string(),
        _ => format!("{problem}."),
    }
}

/// The reason for the log, which gets no SQL.
fn reason(error: &ChangeFailed) -> String {
    match error {
        ChangeFailed::NotSavable(NotSavable::Writes { .. }) => "it does more than read".into(),
        _ => error.to_string(),
    }
}
