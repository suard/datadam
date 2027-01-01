//! The SQL editor: running SQL under the connection's mode.

use super::completion::Typed;
use super::grid::{reset_grid_scroll, scroll_grid_to_top};
use super::result::TAKES_LONG;
use super::shell::log_line;
use super::*;
use crate::ui::format::count;
use crate::ui::highlight::Colours;
use crate::worker::{Analysis, Pick};
use datadam_core::domain::ConnectionMode;
use datadam_core::domain::QueryId;
use datadam_core::domain::failure::MAYBE_NOT_DONE;
use datadam_core::error::OnlyOnce;
use datadam_core::usecase::paging::Ran;
use datadam_core::usecase::run::{Decisions, RunDecision};
use datadam_core::usecase::transaction::{CommitMode, Transaction};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SqlPane {
    Editor,
    Results,
}

/// What the user asked to run, as it was at that moment, while the worker reads
/// it. Nothing was sent to a server yet, or connected. It is gone as soon as the
/// connection gets other settings: see [`App::settings_changed`].
pub(super) struct Analysing {
    /// Only the answer with this number counts.
    pub number: u64,
    /// What this mode did not allow, or asked about, still is not allowed or is
    /// asked about in another one.
    pub mode: ConnectionMode,
    pub database: Option<String>,
    /// A commit or rollback was on its way: then a run did not start.
    pub ending: bool,
    pub since: Instant,
    /// The answer, while it waits for the user to answer something else.
    pub found: Option<(Arc<Script>, Box<Decisions>)>,
}

pub struct SqlTab {
    /// `history` has the whole text, also while it is filling.
    pub editor: Editor,
    /// What was edited in `editor`, to undo it.
    pub(super) history: edit_history::EditHistory,
    pub database: Option<String>,
    /// Split between the editor (top) and the results (bottom).
    pub split: pane_grid::State<SqlPane>,
    pub query: QueryState,
    /// What will run next, when it may.
    pub(super) analysing: Option<Analysing>,
    pub commit_mode: CommitMode,
    /// The transaction on the tab's session.
    pub tx: Transaction,
    /// The run in flight was preceded by `START TRANSACTION`.
    pub began: bool,
    /// A commit (`true`) or rollback (`false`) waiting for the server.
    pub ending: Option<bool>,
    /// Where the session is when no database is chosen.
    pub session_database: SessionDatabase,
    /// Tables were changed since their names were last loaded.
    pub(super) tables_changed: bool,
    /// The saved query that it has.
    pub saved: Option<SavedIn>,
}

/// The saved query of a tab, as it was last saved or opened there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedIn {
    pub id: QueryId,
    pub name: String,
    /// The connection of the query, which can be another than that of the tab.
    pub conn: ConnId,
    /// The kind of server that it was saved for.
    pub driver: DriverKind,
    /// See [`datadam_core::domain::SavedQuery::change`].
    pub change: u64,
    pub text: String,
    pub database: Option<String>,
    /// The tab is on another connection: a save leaves that of the query, and
    /// its database, as they are.
    pub elsewhere: bool,
    /// Its connection was deleted: a save gives it that of the tab.
    pub deleted: bool,
    /// What was chosen in the tab then. Not `database` when that was not there,
    /// or when it came from a typed `USE`.
    pub chosen: Option<String>,
    /// Where a session of the tab starts.
    pub default: Option<String>,
}

impl SqlTab {
    /// For a tab that starts with this text, and has run nothing yet.
    pub(super) fn new(database: Option<String>, sql: String) -> Self {
        let split = pane_grid::State::with_configuration(Configuration::Split {
            axis: Axis::Horizontal,
            ratio: 0.4,
            a: Box::new(Configuration::Pane(SqlPane::Editor)),
            b: Box::new(Configuration::Pane(SqlPane::Results)),
        });
        Self {
            editor: Editor::new(&sql),
            history: edit_history::EditHistory::new(sql),
            database,
            split,
            query: QueryState::default(),
            analysing: None,
            commit_mode: CommitMode::default(),
            tx: Transaction::default(),
            began: false,
            ending: None,
            session_database: SessionDatabase::default(),
            tables_changed: false,
            saved: None,
        }
    }

    /// Its saved query has another text or database than the tab. Undo can
    /// take that back.
    pub fn has_unsaved_query(&self) -> bool {
        self.saved.as_ref().is_some_and(|saved| {
            saved.text != self.history.text() || (!saved.elsewhere && self.moved(saved))
        })
    }

    /// The user chose another database since, or went to one with a `USE`.
    pub(super) fn moved(&self, saved: &SavedIn) -> bool {
        let database = self.query_database(saved.default.as_deref());
        // Without one the session can have ended since, or the database was not
        // there to choose.
        database != saved.database && (database.is_some() || saved.chosen.is_some())
    }

    /// The database that a saved query of this tab gets: the chosen one, or the
    /// one that a typed `USE` went to. `default` is where a session starts.
    pub(super) fn query_database(&self, default: Option<&str>) -> Option<String> {
        let session = || match &self.session_database {
            SessionDatabase::In(Some(now)) if Some(&**now) != default => Some(now.clone()),
            _ => None,
        };
        self.database.clone().or_else(session)
    }

    /// Text is still going into the editor. Until it is there, nothing can be
    /// edited or run.
    pub fn is_filling(&self) -> bool {
        self.editor.is_filling()
    }

    /// The colours of what is in the editor.
    pub fn colours(&self) -> Colours {
        self.history.colours()
    }

    /// The worker reads what the user asked to run. No other run can start.
    pub fn is_analysing(&self) -> bool {
        self.analysing.is_some()
    }

    /// Whether that takes so long that the tab has to show it.
    pub fn analysis_takes_long(&self, now: Instant) -> bool {
        let long = |a: &Analysing| now.saturating_duration_since(a.since) >= TAKES_LONG;
        self.analysing.as_ref().is_some_and(long)
    }
}

/// SQL waiting for "Run anyway": it changes data on a cautious connection, or
/// has an `UPDATE` or `DELETE` without a `WHERE`.
pub struct PendingRun {
    pub tab: TabId,
    pub conn: ConnId,
    pub database: Option<String>,
    pub sql: Arc<Script>,
    /// The statements that write, for the confirmation.
    pub writes: Vec<String>,
    /// The `UPDATE` and `DELETE` statements without a `WHERE`.
    pub unbounded: Vec<String>,
    pub asked: Instant,
}

/// What the user asks to run: all of it (`script`), or what is selected or at the
/// cursor. The worker picks that out of the text.
fn pick(editor: &text_editor::Content, script: bool) -> Pick {
    let text = editor.text();
    Pick {
        cursor: edit_history::offset_of(editor, editor.cursor().position, text.len()),
        text,
        selection: (!script).then(|| editor.selection()).flatten(),
        whole: script,
    }
}

/// Where a query can run again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Again {
    pub conn: ConnId,
    /// Why it may not run on a new session, when the old one is gone.
    pub not_on_new: Option<String>,
}

/// Why the query of a tab can't run again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotAgain {
    /// No query of this tab gave its rows.
    NothingRan,
    Busy,
    NotConnected,
    /// The rows are from before the settings of the connection changed.
    OtherSettings,
    /// It could do something a second time.
    OnlyOnce,
    /// The server refused to run it again for that.
    ChangesSomething,
    /// The session that its rows came from is gone.
    SessionClosed,
    /// The transaction of the tab is open: a mistake would undo what is in it.
    InTransaction,
}

impl NotAgain {
    /// Goes on after "There are more, but".
    pub(super) fn to_get_them(self) -> &'static str {
        match self {
            Self::InTransaction => "commit or roll back first",
            Self::NotConnected => "connect first",
            Self::OtherSettings => {
                "run the query again first: the connection has other settings now"
            }
            Self::ChangesSomething => {
                "the query changes something, so it can't run again to get them"
            }
            Self::SessionClosed => {
                "the session they came from was closed: run the query again to get them"
            }
            Self::NothingRan | Self::Busy | Self::OnlyOnce => {
                "the query can't run again to get them"
            }
        }
    }
}

const TRANSACTION_GONE: &str = "The server closed this tab's session, and with it the open \
                                transaction. Nothing was run; run it again.";

const SESSION_CLOSED: &str = "The session that these rows came from was closed, so nothing was \
                              loaded. Run the query again.";

/// Notes that what a tab shows comes from this query on this server. Before
/// [`App::load_again`], which puts the next thing that is asked for in `asked`.
/// Also for more rows: an answer says for sure which server it was.
fn note_what_ran(tab: &mut TabKind, server: DriverKind, sql: &Arc<Script>, ok: bool) {
    if let TabKind::Data(d) = tab {
        d.loads.shown = d.loads.asked.clone();
        // More rows that do not come leave the others in view.
        if ok {
            d.loads.changed_since = d.loads.changed_during;
        }
        let limit = d.loads.shown.limit;
        d.query.ran = ok.then(|| Ran::of_table(server, sql, limit));
    }
    if let Some(ran) = tab.query_mut().and_then(|q| q.ran.as_mut()) {
        ran.confirm(server);
    }
}

/// What the user goes on looking at when a run is done.
struct ViewAfter {
    /// The user may be looking at the first rows already: they stay where they
    /// are, with the others below them.
    seen: bool,
    /// The table was in view already, and whether it has the same rows. That is not
    /// worth an animation, and the user goes on at the same columns. With the same
    /// rows also at the same height.
    reloaded: Option<bool>,
    selection: Option<GridSelection>,
}

/// Ends the run of a query, and says what of the view stays. Before its result is
/// put there: that takes the selection away, and what was being done (`doing`)
/// is known only here.
fn end_run(query: &mut QueryState, ok: bool, now: Instant) -> ViewAfter {
    query.running = false;
    query.first = None;
    let doing = std::mem::take(&mut query.doing);
    let seen = matches!(doing, Doing::Rest) && ok;
    let reloaded = match doing {
        Doing::Reload { same } if ok => Some(same),
        _ => None,
    };
    if let Some(same) = reloaded {
        if !same {
            query.scroll.y = 0.0;
        }
    } else if !seen {
        // The rows of a table just appear: opening one is no news.
        let opened = matches!(doing, Doing::Load) && ok;
        query.finished = (!opened).then_some(now);
        query.scroll = GridScroll::default();
    }
    ViewAfter {
        seen,
        reloaded,
        selection: query.selection.filter(|_| seen),
    }
}

/// Puts a result in the place of what was there. An error leaves no rows.
fn show_result(
    query: &mut QueryState,
    result: Result<Results, Box<Failure>>,
    selection: Option<GridSelection>,
) {
    match result {
        Ok(results) => {
            query.selected = results.shown;
            query.set_results(results);
            query.selection = selection;
            query.error = None;
        }
        Err(failure) => {
            query.error = Some(*failure);
            query.set_results(Results::default());
        }
    }
}

/// What the user hears of a run: the line in the log, and the toast.
struct Told {
    line: String,
    kind: ToastKind,
    title: String,
    body: String,
}

impl Told {
    /// `not_typed` is the SQL, when that is of Datadam itself. From the result as it
    /// came, before its rows go to the screen.
    fn of(
        label: &str,
        not_typed: Option<&str>,
        result: &Result<Results, Box<Failure>>,
        ms: u128,
    ) -> Self {
        match result {
            Ok(results) => {
                let summary = if results.has_rows {
                    let first = if results.truncated { "first " } else { "" };
                    format!("{first}{}", count(results.rows as u64, "row"))
                } else {
                    format!("{} affected", count(results.affected, "row"))
                };
                let n = count(results.sets.len() as u64, "statement");
                let line = if let Some(sql) = not_typed {
                    let after = format!(" · {summary} in {ms} ms");
                    log_line(&format!("[{label}] "), sql, &after)
                } else {
                    format!("[{label}] {n} executed in {ms} ms")
                };
                Self {
                    line,
                    kind: ToastKind::Success,
                    title: format!("Done: {label}"),
                    body: format!("{n} · {summary} · {ms} ms"),
                }
            }
            Err(failure) => {
                let unknown = failure.explained.title == MAYBE_NOT_DONE;
                let (line, title, body) = match unknown {
                    true => {
                        let text = failure.explained.text.clone();
                        let line = format!("[{label}] {MAYBE_NOT_DONE}: {text}");
                        (line, MAYBE_NOT_DONE, text)
                    }
                    false => {
                        let line = format!("[{label}] {}", failure.full_text());
                        (line, "Failed", failure.summary())
                    }
                };
                Self {
                    line: log_line("", &line, ""),
                    kind: ToastKind::Error,
                    title: format!("{title}: {label}"),
                    body,
                }
            }
        }
    }
}

impl App {
    pub(super) fn sql_mut(&mut self, tab: TabId) -> Option<&mut SqlTab> {
        match &mut self.tab_mut(tab)?.kind {
            TabKind::Sql(s) => Some(s),
            _ => None,
        }
    }

    pub(super) fn editor_action(
        &mut self,
        tab: TabId,
        action: text_editor::Action,
    ) -> Task<Message> {
        if let Some(s) = self.sql_mut(tab) {
            if s.is_filling() {
                s.editor.look(action);
                return Task::none();
            }
            let typed = Typed::by(&action);
            s.history.perform(&mut s.editor, action);
            self.keep_filling(FillTarget::Sql(tab));
            self.follow_typing(tab.into(), typed);
        }
        Task::none()
    }

    fn editor_mut(&mut self, target: FillTarget) -> Option<&mut Editor> {
        match target {
            FillTarget::Sql(tab) => Some(&mut self.sql_mut(tab)?.editor),
            FillTarget::Ddl(tab) => Some(&mut self.structure_mut(tab)?.ddl),
            FillTarget::RowField(i) => self.row_editor.as_mut()?.editor_mut(i),
        }
    }

    /// After text was put in an editor: more goes in with the next message. One that
    /// has to be laid out first asks for it itself: see [`ui::fill::filling`].
    pub(super) fn keep_filling(&mut self, target: FillTarget) {
        let Some(editor) = self.editor_mut(target) else {
            return;
        };
        let old = editor.take_old();
        let next = editor.fill().filter(|fill| !fill.waits());
        let next = next.map(|fill| fill.id().clone());
        if let Some(old) = old {
            self.worker.free(old);
        }
        if let Some(id) = next {
            let go_on = Message::GoOnFilling(target, id);
            self.tasks.push(Task::done(go_on));
        }
    }

    pub(super) fn go_on_filling(&mut self, target: FillTarget, id: &Id) -> Task<Message> {
        if let FillTarget::RowField(i) = target {
            // It says itself which field is next.
            return self.row_editor_message(RowEditorMessage::GoOnFilling(i, id.clone()));
        }
        if self
            .editor_mut(target)
            .is_some_and(|editor| editor.go_on(id))
        {
            self.keep_filling(target);
        }
        Task::none()
    }

    pub(super) fn undo_edit(&mut self, tab: TabId, redo: bool) -> Task<Message> {
        if let Some(s) = self.sql_mut(tab) {
            if s.is_filling() {
                return Task::none();
            }
            if redo {
                s.history.redo(&mut s.editor);
            } else {
                s.history.undo(&mut s.editor);
            }
            self.keep_filling(FillTarget::Sql(tab));
        }
        self.completion = None;
        Task::none()
    }

    pub(super) fn set_database(&mut self, tab: TabId, choice: DbChoice) -> Task<Message> {
        if let Some(s) = self.sql_mut(tab) {
            s.database = choice.0;
        }
        self.completion = None;
        self.load_names(tab);
        Task::none()
    }

    pub(super) fn run_confirmed(&mut self) -> Task<Message> {
        if let Some(p) = self.confirm_run.take() {
            self.start_run(p.tab, p.conn, p.database, p.sql);
        }
        Task::none()
    }

    pub(super) fn run_cancelled(&mut self) -> Task<Message> {
        self.confirm_run = None;
        Task::none()
    }

    pub(super) fn resize_split(&mut self, tab: TabId, e: pane_grid::ResizeEvent) -> Task<Message> {
        if let Some(s) = self.sql_mut(tab) {
            s.split.resize(e.split, e.ratio);
        }
        Task::none()
    }

    /// Has the worker read what the user asked to run, before anything is sent or
    /// connected. [`Self::go_on_with_run`] does the rest.
    pub(super) fn run_sql(&mut self, tab: TabId, script: bool) -> Task<Message> {
        self.completion = None;
        let Some(t) = self.tab(tab) else {
            return Task::none();
        };
        let (mode, dialect) = (self.mode(t.conn), self.dialect(t.conn));
        let TabKind::Sql(s) = &t.kind else {
            return Task::none();
        };
        if s.query.running || s.is_analysing() || s.is_filling() || self.refuses_run() {
            return Task::none();
        }
        let (number, since) = (self.next_number(), self.motion.now);
        let Some(s) = self.sql_mut(tab) else {
            return Task::none();
        };
        let pick = pick(&s.editor, script);
        s.analysing = Some(Analysing {
            number,
            mode,
            database: s.database.clone(),
            ending: s.ending.is_some(),
            since,
            found: None,
        });
        self.send(Request::Analyse {
            tab,
            number,
            pick,
            dialect,
        });
        Task::none()
    }

    /// Whether it is too late to run anything. Says so.
    fn refuses_run(&mut self) -> bool {
        let closing = self.is_leaving();
        if closing {
            self.log(format!("Nothing was run: {ABOUT_TO_CLOSE}"));
            self.toast(ToastKind::Error, "Nothing was run", ABOUT_TO_CLOSE);
        }
        closing
    }

    /// The answer to what [`Self::run_sql`] asked.
    pub(super) fn analysed(&mut self, tab: TabId, number: u64, found: Result<Analysis, String>) {
        let Some(s) = self.sql_mut(tab) else {
            return;
        };
        let Some(asked) = s.analysing.as_mut().filter(|a| a.number == number) else {
            return;
        };
        match found {
            Ok(Some(found)) => {
                asked.found = Some(found);
                self.go_on_with_run(tab);
            }
            Ok(None) => s.analysing = None,
            Err(e) => {
                s.analysing = None;
                self.log(format!("Nothing was run: {e}"));
                self.toast(ToastKind::Error, "Nothing was run", e);
            }
        }
    }

    /// Forgets what is still being read, or waits, in the tabs on `conn`, or in
    /// all of them. For when the user knows: it is only in the log.
    pub(super) fn forget_runs(&mut self, conn: Option<ConnId>, why: &str) {
        for tab in self.take_runs(conn) {
            self.log_in(tab, &format!("Nothing was run: {why}"));
        }
    }

    /// The same, but the tabs get `why` as the error of the run. Says whether
    /// there were any.
    pub(super) fn fail_runs(&mut self, conn: ConnId, why: &str) -> bool {
        let sql = Script::empty(self.dialect(conn));
        let tabs = self.take_runs(Some(conn));
        for &tab in &tabs {
            if let Some(query) = self.tab_mut(tab).and_then(|t| t.kind.query_mut()) {
                query.start();
                query.running = false;
                query.error = Some(Failure::plain(sql.clone(), why.into()));
            }
            self.log_in(tab, why);
        }
        !tabs.is_empty()
    }

    /// Nothing runs any more of what the worker still reads. Gives the tabs that
    /// asked for it.
    fn take_runs(&mut self, conn: Option<ConnId>) -> Vec<TabId> {
        let tabs = self.tabs.iter_mut();
        let tabs = tabs.filter(|t| conn.is_none_or(|conn| conn == t.conn));
        tabs.filter_map(|t| match &mut t.kind {
            TabKind::Sql(s) => s.analysing.take().map(|_| t.id),
            _ => None,
        })
        .collect()
    }

    /// Refuses what was read, asks about it or runs it. The stricter mode counts:
    /// the one of the click or the one of now. Only one question is asked at a
    /// time: a click that was meant for another must not land on this one.
    fn go_on_with_run(&mut self, tab: TabId) {
        let Some(t) = self.tab(tab) else {
            return;
        };
        let TabKind::Sql(s) = &t.kind else {
            return;
        };
        let Some(asked) = &s.analysing else {
            return;
        };
        let Some((_, decisions)) = &asked.found else {
            return;
        };
        let conn = t.conn;
        let mode = asked.mode.stricter(self.mode(conn));
        // To run now would ask for the password again, and forget what is typed.
        let password = self
            .password_prompt
            .as_ref()
            .is_some_and(|p| p.conn == conn);
        // Agreeing to lose transactions must not lose one that starts now.
        let discards = self.confirm_discard.is_some() || self.leave_question().is_some();
        if password || discards || (decisions.asks_in(mode) && self.modal_open()) {
            return;
        }
        let Some(s) = self.sql_mut(tab) else {
            return;
        };
        let Some(Analysing {
            database,
            ending,
            found: Some((sql, decisions)),
            ..
        }) = s.analysing.take()
        else {
            return;
        };
        match decisions.into_mode(mode) {
            RunDecision::Refuse { statement } => {
                // Refuse the whole run: nothing is sent to the server.
                s.query.start();
                let e = format!(
                    "Connection is read only; nothing was run. This statement may change data: {}",
                    one_line(&statement, 120)
                );
                // It is about no place in the SQL, so nothing has to read that.
                let failure = Failure::plain(sql.clone(), e.into());
                self.handle_response(Response::QueryDone {
                    tab,
                    sql,
                    result: Err(Box::new(failure)),
                    lost_session: false,
                    in_transaction: None,
                    session_database: None,
                });
            }
            RunDecision::Confirm { writes, unbounded } => {
                self.confirm_run = Some(PendingRun {
                    tab,
                    conn,
                    database,
                    sql,
                    writes,
                    unbounded,
                    asked: self.motion.now,
                });
                // They would be above the question.
                self.menu = None;
                self.fk_peek = None;
                self.completion = None;
                self.animate(300);
            }
            RunDecision::Run if ending => {}
            RunDecision::Run => self.start_run(tab, conn, database, sql),
        }
    }

    /// Goes on with what waits for another question to be answered.
    pub(super) fn ask_about_runs(&mut self) {
        if self.modal_open() {
            return;
        }
        let waiting = self.tabs.iter().filter_map(|t| match &t.kind {
            TabKind::Sql(s) => {
                let asked = s.analysing.as_ref().filter(|a| a.found.is_some())?;
                Some((asked.number, t.id))
            }
            _ => None,
        });
        if let Some((_, tab)) = waiting.min() {
            self.go_on_with_run(tab);
        }
    }

    pub(super) fn start_run(
        &mut self,
        tab: TabId,
        conn: ConnId,
        database: Option<String>,
        sql: Arc<Script>,
    ) {
        if self.refuses_run() {
            return;
        }
        let mode = self.mode(conn);
        let server = self.server(conn);
        let elsewhere = match database {
            Some(_) => None,
            None => self.elsewhere_on_new_session(tab),
        };
        let settings = self.settings_number(conn);
        let Some(s) = self.sql_mut(tab) else {
            return;
        };
        if s.query.running || s.ending.is_some() {
            return;
        }
        // On another session it would not be part of the transaction, and nobody
        // could roll it back.
        let not_on_new = elsewhere.or_else(|| s.tx.open.then(|| TRANSACTION_GONE.into()));
        s.query.start();
        s.query.asked_with = settings;
        let first = Arc::new(FirstRows::default());
        s.query.first = Some(first.clone());
        let ran = Ran::new(server, &sql, database.clone());
        let max_rows = ran.rows;
        s.query.ran = Some(ran);
        let begin = s.tx.begins_before(s.commit_mode, mode, &sql);
        s.began = begin;
        // It may end the transaction the user agreed to lose and open another.
        self.updates.agreed.retain(|agreed| *agreed != tab);
        let req = Request::Execute {
            conn,
            tab,
            database,
            sql,
            max_rows,
            begin,
            again: false,
            not_on_new,
            first,
            after: None,
        };
        self.dispatch(conn, req);
    }

    /// Shows what came in of the runs that are not done yet.
    pub(super) fn show_first_rows(&mut self) -> Task<Message> {
        let now = self.motion.now;
        let mut scrolls = Vec::new();
        let mut shown = Vec::new();
        for tab in &mut self.tabs {
            let Some(query) = tab.kind.query_mut() else {
                continue;
            };
            let more = matches!(query.doing, Doing::Rest);
            if query.show_first(now) {
                shown.push(tab.id);
                if !more {
                    scrolls.push(reset_grid_scroll(tab.id));
                }
            }
        }
        for tab in shown {
            self.load_fks_for_tab(tab);
        }
        Task::batch(scrolls)
    }

    /// Gets more rows when the user nears the end of those in view.
    pub(super) fn load_more_rows(&mut self) {
        let Some(tab) = self.active_tab.filter(|_| self.export_dialog.is_none()) else {
            return;
        };
        let Some(ran) = self
            .tab(tab)
            .and_then(|t| t.kind.query())
            .and_then(QueryState::wants_more)
        else {
            return;
        };
        let Ok(Again { conn, not_on_new }) = self.can_ask_again(tab) else {
            return;
        };
        let mut after = None;
        if let Some(q) = self.tab_mut(tab).and_then(|t| t.kind.query_mut()) {
            q.start_beside(Doing::More);
            q.ran = Some(ran.clone());
            after = q.selected_result().map(|rs| rs.rows.clone());
        }
        self.send(Request::Execute {
            conn,
            tab,
            database: ran.database,
            sql: ran.sql,
            max_rows: ran.rows,
            begin: false,
            again: true,
            not_on_new,
            first: Arc::default(),
            after,
        });
    }

    /// When there is a reason that the query never runs again, the next copy or
    /// export takes the loaded rows, and says why.
    pub(super) fn remember_refusal(&mut self, tab: TabId, why: Option<OnlyOnce>) {
        let query = self.tab_mut(tab).and_then(|t| t.kind.query_mut());
        if let (Some(why), Some(ran)) = (why, query.and_then(|q| q.ran.as_mut())) {
            ran.refuse(why);
        }
    }

    /// Whether the query of a tab can run again where it ran, or why not. The
    /// one place that decides this. Never connects for it.
    pub fn can_ask_again(&self, tab: TabId) -> Result<Again, NotAgain> {
        let t = self.tab(tab).ok_or(NotAgain::NothingRan)?;
        let sql_tab = match &t.kind {
            TabKind::Sql(s) => Some(s),
            _ => None,
        };
        let query = t.kind.query().ok_or(NotAgain::NothingRan)?;
        let ran = query.ran.as_ref().ok_or(NotAgain::NothingRan)?;
        if query.running || sql_tab.is_some_and(|s| s.is_analysing() || s.ending.is_some()) {
            return Err(NotAgain::Busy);
        }
        match ran.refused() {
            Some(OnlyOnce::ChangesSomething) => return Err(NotAgain::ChangesSomething),
            Some(OnlyOnce::SessionClosed(_)) => return Err(NotAgain::SessionClosed),
            None => {}
        }
        if !self.conns.get(&t.conn).is_some_and(ConnState::is_connected) {
            return Err(NotAgain::NotConnected);
        }
        if query.shows_other_than(self.settings_number(t.conn)) {
            return Err(NotAgain::OtherSettings);
        }
        if !ran.can_repeat() {
            return Err(NotAgain::OnlyOnce);
        }
        let Some(s) = sql_tab else {
            // The rows of a table do not come from a session of the tab.
            return Ok(Again {
                conn: t.conn,
                not_on_new: None,
            });
        };
        // An error would end the user's transaction, or its changes with it.
        if s.tx.open {
            return Err(NotAgain::InTransaction);
        }
        let not_on_new = match ran.database.as_deref().filter(|d| !d.is_empty()) {
            Some(_) => None,
            // Where names are looked up went with the session.
            None => Some(
                self.elsewhere_on_new_session(tab)
                    .unwrap_or_else(|| SESSION_CLOSED.into()),
            ),
        };
        Ok(Again {
            conn: t.conn,
            not_on_new,
        })
    }

    /// What the bar says after the number of rows, when not all are loaded.
    pub fn about_more(&self, tab: TabId) -> &'static str {
        let Some(q) = self.tab(tab).and_then(|t| t.kind.query()) else {
            return "";
        };
        if q.sort.is_some() {
            return " · only these are sorted, ORDER BY sorts all";
        }
        if q.results.len() > 1 {
            return " · run this statement alone for more";
        }
        match self.can_ask_again(tab) {
            Ok(_) if q.grows() => " · scroll for more",
            Err(NotAgain::InTransaction) if q.grows() => " · commit or roll back to load more",
            _ => "",
        }
    }

    /// The answer to [`Self::load_more_rows`].
    pub(super) fn more_rows(&mut self, tab: TabId, result: Result<Results, Box<Failure>>) {
        let Some(q) = self.tab_mut(tab).and_then(|t| t.kind.query_mut()) else {
            return;
        };
        q.running = false;
        q.doing = Doing::Run;
        let goes_on = match result {
            Ok(results) => {
                let goes_on = results.goes_on;
                let selection = q.selection.filter(|_| goes_on);
                q.set_results(results);
                q.selection = selection;
                goes_on
            }
            Err(failure) => {
                let e = failure.said;
                // What is there stays, and it is not asked again and again.
                if let Some(ran) = &mut q.ran {
                    ran.stop_growing();
                }
                self.remember_refusal(tab, failure.only_once);
                self.log(format!("Could not load more rows: {e}"));
                self.toast(ToastKind::Error, "Could not load more rows", e.to_string());
                return;
            }
        };
        if !goes_on {
            self.toast(
                ToastKind::Info,
                "The rows changed place",
                "The server gave them in another order, or they were changed. ORDER BY a key keeps them in place.",
            );
        }
    }

    /// What to tell when the server closed the session of a tab without a
    /// chosen database, before a run.
    fn elsewhere_on_new_session(&self, tab: TabId) -> Option<String> {
        let now = self.place_on_new_session(tab)?;
        Some(format!(
            "The server closed this tab's session, so it {now}. Nothing was run; run it again."
        ))
    }

    /// Where a tab without a chosen database is on a new session, as in "it is back
    /// in shop". That starts in the database from the settings; `None` when that is
    /// what the bar shows, so nothing changes.
    pub(super) fn place_on_new_session(&self, tab: TabId) -> Option<String> {
        let t = self.tab(tab)?;
        let config = self.config.get(t.conn)?;
        let TabKind::Sql(s) = &t.kind else {
            return None;
        };
        if config.driver.dialect() != Dialect::MySql {
            return None;
        }
        let in_settings = config.default_schema().filter(|d| !d.is_empty());
        match &s.session_database {
            SessionDatabase::FromSettings => return None,
            SessionDatabase::In(shown) if *shown == in_settings => return None,
            SessionDatabase::In(_) | SessionDatabase::Unknown => {}
        }
        Some(match in_settings {
            Some(database) => format!("is back in {database}"),
            None => "is in no database now".into(),
        })
    }

    /// What a run or a load gave. `session_database` is where the session of the tab is
    /// now, when that is known. The order matters: each part says what it relies on.
    fn query_done(
        &mut self,
        tab: TabId,
        sql: &Arc<Script>,
        result: Result<Results, Box<Failure>>,
        session_database: Option<SessionDatabase>,
    ) {
        let now = self.motion.now;
        let active = self.active_tab == Some(tab);
        let Some(t) = self.tab(tab) else {
            return;
        };
        let (label, server) = (self.tab_label(t), self.server(t.conn));
        let Some(t) = self.tab_mut(tab) else {
            return;
        };
        t.unseen = !active;
        note_what_ran(&mut t.kind, server, sql, result.is_ok());
        if let (TabKind::Sql(s), Some(now)) = (&mut t.kind, session_database) {
            s.session_database = now;
            self.load_names(tab);
        }
        let Some(t) = self.tab_mut(tab) else {
            return;
        };
        if matches!(t.kind.query(), Some(q) if matches!(q.doing, Doing::More)) {
            t.unseen = false;
            self.more_rows(tab, result);
            return;
        }
        let is_table = matches!(t.kind, TabKind::Data(_));
        let Some(query) = t.kind.query_mut() else {
            return;
        };
        let view = end_run(query, result.is_ok(), now);
        let elapsed = query.started.map(|s| s.elapsed()).unwrap_or_default();
        // Nobody typed the query of a table, so the log says what it was.
        let not_typed = is_table.then(|| sql.text());
        let told = Told::of(&label, not_typed, &result, elapsed.as_millis());
        show_result(query, result, view.selection);
        self.keep_view(tab, &view);
        // A data tab in view shows its new rows itself (e.g. after a
        // sort click), so a success toast would only be noise.
        let quiet = active && is_table && told.kind == ToastKind::Success;
        self.tell_run(told, quiet);
        self.animate(1200);
        // Last, as both can send a request. The second only does that now that
        // this load is not running any more, and takes its place.
        self.load_fks_for_tab(tab);
        self.load_again(tab);
    }

    /// Scrolls the grid to where [`end_run`] left it, which has the new rows by now.
    fn keep_view(&mut self, tab: TabId, view: &ViewAfter) {
        match view.reloaded {
            Some(true) => {}
            Some(false) => self.tasks.push(scroll_grid_to_top(tab)),
            None if view.seen => {}
            None => self.tasks.push(reset_grid_scroll(tab)),
        }
        // A menu of a cell is about the row that was there.
        let of_cell = |m: &OpenMenu| matches!(m.menu, Menu::Cell { tab: t, .. } if t == tab);
        if !view.seen && self.menu.as_ref().is_some_and(of_cell) {
            self.menu = None;
        }
    }

    fn tell_run(&mut self, told: Told, quiet: bool) {
        self.log_cut(told.line);
        if quiet {
            // The rows are the news, not the line about them: that was just
            // marked as new.
            self.log_at = None;
        } else {
            self.toast(told.kind, told.title, told.body);
        }
    }

    /// What a run, a load or more rows gave, for a tab that still waits for it.
    pub(super) fn run_answered(
        &mut self,
        tab: TabId,
        sql: &Arc<Script>,
        result: Result<Results, Box<Failure>>,
        lost_session: bool,
        in_transaction: Option<bool>,
        session_database: Option<SessionDatabase>,
    ) {
        // Asked before the transaction is followed, which forgets what was open.
        let maybe_done = lost_session && self.may_be_done(tab, sql);
        let result = result.map_err(|failure| match maybe_done && failure.no_answer {
            true => Box::new(Failure::unknown(sql.clone(), &failure.said.to_string())),
            false => failure,
        });
        // Before the rest: a lost session puts the tab back in the database from
        // the settings, and `session_database` can know better.
        self.follow_transaction(tab, sql, result.is_ok(), lost_session, in_transaction);
        self.query_done(tab, sql, result, session_database);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use datadam_core::domain::Cell;
    use datadam_core::error::DbError;
    use datadam_core::testing::{failure_of, script, table_script};
    use datadam_core::usecase::paging::FIRST_ROWS;

    fn cells(rows: usize) -> Vec<Vec<Cell>> {
        (0..rows).map(|n| vec![Cell::Text(n.to_string())]).collect()
    }

    fn set(rows: usize) -> ResultSet {
        let column = |name: &str| ColumnMeta {
            name: name.into(),
            type_name: "INT".into(),
            origin: None,
        };
        ResultSet {
            columns: vec![column("id")],
            rows: cells(rows).into(),
            ..ResultSet::default()
        }
    }

    fn app() -> App {
        let ports = datadam_core::testing::ports();
        let start = Start::load(&ports);
        App::new(Worker::new(ports), start)
    }

    /// An app with the first rows of `sql` in its tab.
    fn first_rows_of(driver: DriverKind, database: Option<&str>, sql: &str) -> (App, TabId) {
        let mut app = app();
        let cfg = ConnectionConfig::new(driver);
        let conn = cfg.id;
        app.config.upsert(cfg);
        connected(&mut app, conn, driver);
        let database: Option<String> = database.map(Into::into);
        let _ = app.update(Message::Do(Action::OpenSql {
            conn,
            database: database.clone(),
            sql: String::new(),
        }));
        let tab = app.active_tab.unwrap();
        app.start_run(tab, conn, database, script(driver.dialect(), sql));
        let _ = app.update(done(tab, Ok(vec![first_of_more()])));
        (app, tab)
    }

    /// Whatever the tab began since: the transaction went with the session.
    #[test]
    fn that_the_session_was_lost_is_heard_of_also_when_the_run_was_overtaken() {
        let (mut app, tab) = first_rows_of(DriverKind::MariaDb, None, "SELECT 1");
        let conn = app.tab(tab).unwrap().conn;
        for (sessions_ended, open) in [(false, false), (true, true)] {
            let run = || Request::Execute {
                conn,
                tab,
                sql: script(Dialect::MySql, "SELECT 1"),
                database: None,
                max_rows: FIRST_ROWS,
                begin: false,
                again: false,
                not_on_new: None,
                first: Arc::default(),
                after: None,
            };
            let sent = app.number(&run()).unwrap();
            if sessions_ended {
                app.end_transactions_of(conn);
            }
            let t = app.tab_mut(tab).unwrap();
            let TabKind::Sql(s) = &mut t.kind else {
                panic!("no SQL tab");
            };
            s.tx.open = true;
            app.number(&run());
            let _ = app.update(Message::Answered {
                sent: Box::new(sent),
                response: Response::QueryDone {
                    tab,
                    sql: script(Dialect::MySql, "SELECT 1"),
                    result: Err(failure_of(
                        &script(Dialect::MySql, "SELECT 1"),
                        DbError::Unreachable("broken pipe".into()),
                    )),
                    lost_session: true,
                    in_transaction: Some(false),
                    session_database: Some(SessionDatabase::FromSettings),
                },
            });
            let TabKind::Sql(s) = &app.tab(tab).unwrap().kind else {
                panic!("no SQL tab");
            };
            assert_eq!(s.tx.open, open);
        }
    }

    fn connected(app: &mut App, conn: ConnId, flavor: DriverKind) {
        let info = ServerInfo {
            version: "1".into(),
            flavor,
        };
        let _ = app.update(Message::Worker(Response::Connected(conn, Ok(info))));
    }

    fn first_of_more() -> ResultSet {
        ResultSet {
            truncated: true,
            ..set(FIRST_ROWS)
        }
    }

    #[test]
    fn a_function_that_can_do_anything_is_not_asked_again() {
        for driver in DriverKind::ALL {
            for (sql, again) in [
                ("SELECT nextval('s')", false),
                ("SELECT NEXTVAL(s) FROM t", false),
                ("SELECT schrijf(id) FROM groot", false),
                ("SELECT upper(naam) FROM groot", true),
            ] {
                let (mut app, tab) = first_rows_of(driver, None, sql);
                let what = format!("{driver:?}: {sql}");
                let more = [" · scroll for more", ""][usize::from(!again)];
                assert_eq!(app.about_more(tab), more, "{what}");
                let why = app.can_ask_again(tab).err();
                assert_eq!(why, (!again).then_some(NotAgain::OnlyOnce), "{what}");
                scroll_to_row(&mut app, 900);
                assert_eq!(query(&app).running, again, "{what}");
            }
        }
    }

    /// The saved connection can say MySQL while it is a MariaDB server, and
    /// that has other functions.
    #[test]
    fn the_server_that_answers_decides_what_is_known() {
        let mut app = app();
        let cfg = ConnectionConfig::new(DriverKind::MySql);
        let conn = cfg.id;
        app.config.upsert(cfg);
        let _ = app.update(Message::Do(Action::OpenSql {
            conn,
            database: None,
            sql: String::new(),
        }));
        let tab = app.active_tab.unwrap();
        let sql = script(Dialect::MySql, "SELECT any_value(a) FROM t");
        app.start_run(tab, conn, None, sql);
        connected(&mut app, conn, DriverKind::MariaDb);
        let _ = app.update(done(tab, Ok(vec![first_of_more()])));
        assert_eq!(app.can_ask_again(tab), Err(NotAgain::OnlyOnce));
    }

    #[test]
    fn nothing_runs_again_in_an_open_transaction() {
        for driver in DriverKind::ALL {
            let (mut app, tab) = first_rows_of(driver, None, "SELECT id FROM groot");
            let open = |app: &mut App, open| {
                let Some(TabKind::Sql(s)) = app.tab_mut(tab).map(|t| &mut t.kind) else {
                    panic!("no SQL tab");
                };
                s.tx.open = open;
            };
            open(&mut app, true);
            scroll_to_row(&mut app, 900);
            assert!(!query(&app).running, "{driver:?}");
            assert_eq!(app.can_ask_again(tab), Err(NotAgain::InTransaction));
            assert_eq!(app.about_more(tab), " · commit or roll back to load more");
            let _ = app.update(Message::OpenExport(tab));
            let _ = app.update(Message::Export(ExportMessage::Copy));
            assert!(!query(&app).running, "{driver:?}");
            app.export_dialog = None;

            open(&mut app, false);
            assert_eq!(app.about_more(tab), " · scroll for more");
            scroll_to_row(&mut app, 901);
            assert!(query(&app).running, "{driver:?}");
        }
    }

    #[test]
    fn without_a_chosen_database_only_the_same_session_will_do() {
        for driver in DriverKind::ALL {
            let sql = "SELECT id FROM groot";
            let (app, tab) = first_rows_of(driver, None, sql);
            let why = app.can_ask_again(tab).unwrap().not_on_new;
            assert_eq!(why.as_deref(), Some(SESSION_CLOSED), "{driver:?}");
            let (app, tab) = first_rows_of(driver, Some("shop"), sql);
            assert_eq!(app.can_ask_again(tab).unwrap().not_on_new, None);
        }
    }

    #[test]
    fn it_says_why_a_query_can_not_run_again() {
        let new = || first_rows_of(DriverKind::MySql, None, "SELECT id FROM groot");
        let (mut app, tab) = new();
        assert_eq!(app.can_ask_again(tab + 1), Err(NotAgain::NothingRan));
        let conn = app.tab(tab).unwrap().conn;
        app.tabs[0].kind.query_mut().unwrap().running = true;
        assert_eq!(app.can_ask_again(tab), Err(NotAgain::Busy));
        app.tabs[0].kind.query_mut().unwrap().running = false;
        assert!(app.can_ask_again(tab).is_ok());
        app.tabs[0].kind.query_mut().unwrap().loaded_with += 1;
        assert_eq!(app.can_ask_again(tab), Err(NotAgain::OtherSettings));
        app.conns.remove(&conn);
        assert_eq!(app.can_ask_again(tab), Err(NotAgain::NotConnected));
        app.tabs[0].kind.query_mut().unwrap().ran = None;
        assert_eq!(app.can_ask_again(tab), Err(NotAgain::NothingRan));
    }

    /// An app with a run going on in its tab.
    fn running() -> (App, TabId, Arc<FirstRows>) {
        let mut app = app();
        let cfg = ConnectionConfig::new(DriverKind::MariaDb);
        let conn = cfg.id;
        app.config.upsert(cfg);
        let info = ServerInfo {
            version: "11.4.5-MariaDB".into(),
            flavor: DriverKind::MariaDb,
        };
        let _ = app.update(Message::Worker(Response::Connected(conn, Ok(info))));
        let _ = app.update(Message::Do(Action::OpenSql {
            conn,
            database: None,
            sql: "SELECT 1".into(),
        }));
        let tab = app.active_tab.unwrap();
        app.start_run(tab, conn, None, script(Dialect::MySql, "SELECT 1"));
        let first = query(&app).first.clone().expect("a run");
        (app, tab, first)
    }

    fn query(app: &App) -> &QueryState {
        app.tabs[0].kind.query().unwrap()
    }

    fn done(tab: TabId, result: Result<Vec<ResultSet>, DbError>) -> Message {
        Message::Worker(Response::QueryDone {
            tab,
            sql: script(Dialect::MySql, "SELECT 1"),
            result: result
                .map(Into::into)
                .map_err(|e| failure_of(&script(Dialect::MySql, "SELECT 1"), e)),
            lost_session: false,
            in_transaction: None,
            session_database: None,
        })
    }

    fn offer(first: &FirstRows, rows: usize) {
        first.offer(Instant::now(), &set(0).columns, &cells(rows));
    }

    #[test]
    fn the_first_rows_are_there_before_the_run_is_done() {
        let (mut app, tab, first) = running();
        offer(&first, 5);
        let _ = app.update(Message::Frame(Instant::now()));
        assert!(!query(&app).shows_rows(), "more are about to come");
        offer(&first, FirstRows::COUNT);
        let _ = app.update(Message::Frame(Instant::now()));
        let q = query(&app);
        assert!(q.running && q.shows_rows());
        assert_eq!(q.selected_result().unwrap().rows.len(), FirstRows::COUNT);
        let _ = app.update(Message::OpenExport(tab));
        assert!(app.export_dialog.is_none(), "it would lack rows");

        // What the user does with them stays when the others arrive.
        let _ = app.update(Message::CellPress {
            tab,
            row: 3,
            col: 0,
        });
        let selection = query(&app).selection;
        assert!(selection.is_some());
        let _ = app.update(done(tab, Ok(vec![set(900)])));
        let q = query(&app);
        assert!(!q.running);
        assert_eq!(q.selected_result().unwrap().rows.len(), 900);
        assert_eq!(q.selection, selection);
    }

    #[test]
    fn a_run_that_fails_halfway_leaves_no_rows() {
        let (mut app, tab, first) = running();
        offer(&first, FirstRows::COUNT);
        let _ = app.update(Message::Frame(Instant::now()));
        let _ = app.update(done(tab, Err(DbError::Query("gone".into()))));
        let q = query(&app);
        assert!(!q.running && q.results.is_empty() && q.error.is_some());
        // Rows that come after the end are for nobody.
        offer(&first, FirstRows::COUNT);
        let _ = app.update(Message::Frame(Instant::now()));
        assert!(query(&app).results.is_empty());
    }

    /// A result of which only the first rows are loaded.
    fn first_page() -> (App, TabId) {
        let (mut app, tab, _) = running();
        let page = ResultSet {
            truncated: true,
            ..set(FIRST_ROWS)
        };
        let _ = app.update(done(tab, Ok(vec![page])));
        (app, tab)
    }

    fn scroll_to_row(app: &mut App, row: usize) {
        let q = app.tabs[0].kind.query_mut().unwrap();
        q.scroll.y = row as f32 * crate::ui::results::ROW_HEIGHT;
        q.scroll.height = 200.0;
        let _ = app.update(Message::Frame(Instant::now()));
    }

    #[test]
    fn scrolling_gets_more_rows() {
        let (mut app, tab) = first_page();
        assert!(!query(&app).running && query(&app).grows());
        scroll_to_row(&mut app, 100);
        assert!(!query(&app).running, "the end is far away");
        scroll_to_row(&mut app, 600);
        let q = query(&app);
        assert!(q.running && q.shows_rows() && matches!(q.doing, Doing::More));
        assert_eq!(q.ran.as_ref().unwrap().rows, 10 * FIRST_ROWS);

        let (toasts, scroll) = (app.toasts.len(), q.scroll.y);
        let _ = app.update(Message::CellPress {
            tab,
            row: 7,
            col: 0,
        });
        let selection = query(&app).selection;
        let _ = app.update(done(tab, Ok(vec![set(2500)])));
        let q = query(&app);
        assert_eq!(q.selected_result().unwrap().rows.len(), 2500);
        assert_eq!((q.selection, q.scroll.y), (selection, scroll));
        assert!(!q.running && !q.grows());
        assert_eq!(app.toasts.len(), toasts, "it is not news");
    }

    #[test]
    fn rows_that_changed_place_are_said_to() {
        let (mut app, tab) = first_page();
        scroll_to_row(&mut app, 900);
        let mut other = cells(2500);
        other.reverse();
        let other = ResultSet {
            rows: other.into(),
            ..set(0)
        };
        let mut answer = done(tab, Ok(vec![other]));
        if let Message::Worker(Response::QueryDone {
            result: Ok(results),
            ..
        }) = &mut answer
        {
            results.goes_on = false;
        }
        let _ = app.update(answer);
        assert_eq!(app.toasts.last().unwrap().title, "The rows changed place");
    }

    #[test]
    fn a_failure_to_get_more_keeps_what_is_there() {
        let (mut app, tab) = first_page();
        scroll_to_row(&mut app, 900);
        let _ = app.update(done(tab, Err(DbError::Query("gone".into()))));
        scroll_to_row(&mut app, 901);
        let q = query(&app);
        assert!(!q.running && q.error.is_none(), "it does not go on trying");
        assert_eq!(q.selected_result().unwrap().rows.len(), FIRST_ROWS);
    }

    #[test]
    fn an_export_is_of_all_rows_and_keeps_the_screen() {
        let (mut app, tab) = first_page();
        let _ = app.update(Message::OpenExport(tab));
        assert!(app.export_dialog.as_ref().unwrap().whole);
        let _ = app.update(Message::Export(ExportMessage::Copy));
        let q = query(&app);
        assert!(app.export_dialog.is_none());
        assert!(q.running && q.shows_rows() && matches!(q.doing, Doing::Export(_)));
        let _ = app.update(Message::Worker(Response::Exported {
            tab,
            sql: script(Dialect::MySql, "SELECT 1"),
            copy: Some(1),
            result: Ok(Exported {
                rows: 5000,
                path: None,
                text: "id".into(),
                chars: 2,
                speed: Default::default(),
            }),
            lost_session: false,
            in_transaction: None,
        }));
        assert!(!query(&app).running);
        assert_eq!(query(&app).results[0].rows.len(), FIRST_ROWS);
        assert_eq!(app.toasts.last().unwrap().title, "Copied to clipboard");

        // With all rows there, nothing has to run.
        let _ = app.update(Message::Run { tab, script: false });
        let _ = app.update(done(tab, Ok(vec![set(5)])));
        let _ = app.update(Message::OpenExport(tab));
        assert!(!app.export_dialog.as_ref().unwrap().whole);
    }

    /// A data tab with a limit of 2 that `rows` rows came for.
    fn table_tab(filter: &str, rows: usize) -> (App, TabId) {
        let (mut app, sql_tab, _) = running();
        let conn = app.tab(sql_tab).unwrap().conn;
        app.tabs.clear();
        app.open_data(conn, "shop".into(), "item".into(), Some(filter.into()));
        let tab = app.active_tab.unwrap();
        let _ = app.update(table_rows(tab, "SELECT * FROM shop.item LIMIT 200", 0));
        let _ = app.update(Message::Limit(tab, "2".into()));
        app.reload_data(tab);
        let filter = match filter {
            "" => String::new(),
            filter => format!(" WHERE {filter}"),
        };
        let select = format!("SELECT * FROM shop.item{filter} LIMIT 2");
        let _ = app.update(table_rows(tab, &select, rows));
        (app, tab)
    }

    fn table_rows(tab: TabId, sql: &str, rows: usize) -> Message {
        let limit = sql.rsplit(' ').next().unwrap().parse().unwrap();
        Message::Worker(Response::QueryDone {
            tab,
            sql: table_script(Dialect::MySql, sql, limit),
            result: Ok(vec![set(rows)].into()),
            lost_session: false,
            in_transaction: None,
            session_database: None,
        })
    }

    #[test]
    fn an_export_of_a_table_is_not_held_to_its_limit() {
        for (filter, label, sql) in [
            ("", "All rows of the table", "SELECT * FROM shop.item"),
            (
                "id > 1",
                "All rows that match WHERE",
                "SELECT * FROM shop.item WHERE id > 1",
            ),
        ] {
            let (mut app, tab) = table_tab(filter, 2);
            // What is typed but not loaded does not count.
            let _ = app.update(Message::Limit(tab, "500".into()));
            if let Some(TabKind::Data(d)) = app.tab_mut(tab).map(|t| &mut t.kind) {
                d.filter.set("id = 7");
            }
            let _ = app.update(Message::OpenExport(tab));
            let dialog = app.export_dialog.as_ref().unwrap();
            assert!(dialog.whole && dialog.part().is_none());
            assert_eq!(dialog.all_label, label);
            assert_eq!(query(&app).unread().unwrap().sql.text(), sql);
            assert!(!query(&app).grows(), "scrolling keeps to the limit");
            let _ = app.update(Message::Export(ExportMessage::Copy));
            assert!(matches!(query(&app).doing, Doing::Export(_)));
        }
        // Fewer rows than the limit: they are all there.
        let (mut app, tab) = table_tab("", 1);
        let _ = app.update(Message::OpenExport(tab));
        let dialog = app.export_dialog.as_ref().unwrap();
        assert!(!dialog.whole && dialog.part().is_none());
    }

    #[test]
    fn a_table_filter_that_could_write_is_not_run_again_for_an_export() {
        let (mut app, tab) = table_tab("schrijf(id) > 0", 2);
        let _ = app.update(Message::OpenExport(tab));
        let dialog = app.export_dialog.as_ref().unwrap();
        assert!(!dialog.whole);
        let why = "There can be more, but the query can't run again to get them.";
        assert_eq!(dialog.part(), Some(why));
    }

    #[test]
    fn a_table_that_changed_during_its_export_loads_after_it() {
        let (mut app, tab) = table_tab("", 2);
        let _ = app.update(Message::CopyResult(tab));
        app.reload_data(tab);
        assert!(matches!(query(&app).doing, Doing::Export(_)));
        let _ = app.update(Message::Worker(Response::Exported {
            tab,
            sql: Script::empty(Dialect::MySql),
            copy: Some(1),
            result: Err(DbError::Other("the disk is full".into())),
            lost_session: false,
            in_transaction: None,
        }));
        let q = query(&app);
        assert!(q.running && matches!(q.doing, Doing::Reload { .. }));
    }

    /// The rows that the screen says an export has at some times, in
    /// milliseconds, with the rows that are written by then.
    fn progress_of_export(animations: bool, at: &[(u64, u64)]) -> Vec<u64> {
        let (mut app, _) = first_page();
        app.motion.enabled = animations;
        let written = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let q = app.tabs[0].kind.query_mut().unwrap();
        q.start_beside(Doing::Export(Exporting::new(written.clone())));
        let started = q.started.unwrap();
        let shown = at.iter().map(|&(ms, rows)| {
            written.store(rows, std::sync::atomic::Ordering::Relaxed);
            let _ = app.update(Message::Frame(started + Duration::from_millis(ms)));
            match &query(&app).doing {
                Doing::Export(e) => e.rows,
                other => panic!("{other:?}"),
            }
        });
        shown.collect()
    }

    #[test]
    fn the_rows_of_an_export_count_evenly_to_what_is_written() {
        let at = [
            (250, 20_000),
            (500, 40_000),
            (625, 90_000),
            (750, 90_000),
            (1000, 100_000),
            (1250, 100_000),
            (1500, 100_000),
        ];
        let shown = [0, 0, 10_000, 20_000, 40_000, 70_000, 100_000];
        assert_eq!(progress_of_export(true, &at), shown);
    }

    #[test]
    fn the_rows_of_an_export_change_twice_a_second_without_animations() {
        let at = [(500, 40_000), (750, 90_000), (1000, 100_000)];
        let shown = [40_000, 40_000, 100_000];
        assert_eq!(progress_of_export(false, &at), shown);
    }

    #[test]
    fn a_copy_of_all_rows_says_why_it_has_only_those_loaded() {
        let sql = "SELECT id FROM groot";
        let (mut app, tab) = first_rows_of(DriverKind::MariaDb, None, sql);
        assert_eq!(app.only_loaded(tab), None, "it runs again for them");
        let set_open = |app: &mut App, open| {
            if let Some(TabKind::Sql(s)) = app.tab_mut(tab).map(|t| &mut t.kind) {
                s.tx.open = open;
            }
        };
        set_open(&mut app, true);
        let why = app.only_loaded(tab).expect("a reason");
        assert_eq!(why, "There are more, but commit or roll back first.");
        set_open(&mut app, false);

        // The server refuses the second run: the next copy has what is loaded.
        let _ = app.update(Message::CopyResult(tab));
        assert!(matches!(query(&app).doing, Doing::Export(_)));
        let _ = app.update(Message::Worker(Response::Exported {
            tab,
            sql: script(Dialect::MySql, sql),
            copy: Some(app.copies),
            result: Err(DbError::OnlyOnce(OnlyOnce::ChangesSomething)),
            lost_session: false,
            in_transaction: None,
        }));
        assert_eq!(app.toasts.last().unwrap().title, "Copy failed");
        let why = app.only_loaded(tab).expect("a reason");
        let said =
            "There are more, but the query changes something, so it can't run again to get them.";
        assert_eq!(why, said);
    }

    /// An export of all rows that failed, to the clipboard or to a file.
    fn failed_export(app: &mut App, tab: TabId, copy: bool, error: DbError) {
        if copy {
            let _ = app.update(Message::CopyResult(tab));
        } else {
            let ran = query(app).unread().expect("more rows").clone();
            let job = ExportJob {
                sql: ran.sql,
                database: ran.database,
                format: export::Format::Csv,
                options: export::Options {
                    header: true,
                    null: "",
                    table: String::new(),
                    dialect: Dialect::MySql,
                },
                path: Some("t.csv".into()),
                line_break: true,
                written: Arc::default(),
                stop: Arc::default(),
            };
            let job = Some(Box::new(job));
            let _ = app.update(Message::ExportTo { tab, job });
        }
        assert!(matches!(query(app).doing, Doing::Export(_)));
        let _ = app.update(Message::Worker(Response::Exported {
            tab,
            sql: script(Dialect::MySql, "SELECT id FROM groot"),
            copy: copy.then_some(app.copies),
            result: Err(error),
            lost_session: false,
            in_transaction: None,
        }));
    }

    /// Whatever found out: a copy, an export or scrolling.
    #[test]
    fn only_a_query_that_never_runs_again_leaves_it_at_the_loaded_rows() {
        let closed = || OnlyOnce::SessionClosed(SESSION_CLOSED.into());
        let gone = "There are more, but the session they came from was closed: run the query \
                    again to get them.";
        let changes = "There are more, but the query changes something, so it can't run again \
                       to get them.";
        for (error, reason) in [
            (DbError::OnlyOnce(closed()), Some(gone)),
            (DbError::OnlyOnce(OnlyOnce::ChangesSomething), Some(changes)),
            (DbError::Other("t.csv: the disk is full".into()), None),
            (DbError::Query("deadlock".into()), None),
            (DbError::Unreachable("broken pipe".into()), None),
        ] {
            for by in ["copy", "file", "scroll"] {
                let sql = "SELECT id FROM groot";
                let (mut app, tab) = first_rows_of(DriverKind::MariaDb, None, sql);
                if by == "scroll" {
                    scroll_to_row(&mut app, 900);
                    let _ = app.update(done(tab, Err(error.clone())));
                    assert_eq!(app.about_more(tab), "", "it does not go on trying");
                } else {
                    failed_export(&mut app, tab, by == "copy", error.clone());
                    let more = app.about_more(tab);
                    assert_eq!(more.is_empty(), reason.is_some(), "{by}: {error:?}");
                }
                let said = &app.toasts.last().unwrap().body;
                assert_eq!(*said, error.to_string());
                assert_eq!(app.only_loaded(tab).as_deref(), reason, "{by}: {error:?}");
                let _ = app.update(Message::OpenExport(tab));
                let whole = app.export_dialog.as_ref().unwrap().whole;
                assert_eq!(whole, reason.is_none(), "{by}: {error:?}");
                app.export_dialog = None;
                let _ = app.update(Message::CopyResult(tab));
                assert_eq!(query(&app).running, reason.is_none(), "{by}: {error:?}");
            }
        }
    }

    #[test]
    fn what_could_not_be_exported_is_said_in_a_whole_sentence() {
        let sql = "SELECT id FROM groot";
        let asked = || {
            let (mut app, tab) = first_rows_of(DriverKind::MariaDb, None, sql);
            let _ = app.update(Message::OpenExport(tab));
            (app, tab)
        };
        let said = |mut app: App| {
            let _ = app.update(Message::Export(ExportMessage::Copy));
            let toast = app.toasts.pop().unwrap();
            assert_eq!(toast.title, "Nothing was exported");
            toast.body
        };
        let (mut app, _) = asked();
        app.tabs[0].kind.query_mut().unwrap().loaded_with += 1;
        assert_eq!(
            said(app),
            "There are more rows, but run the query again first: the connection has other \
             settings now."
        );
        // While the user chose a file, scrolling found out that it writes.
        let (mut app, tab) = asked();
        let ran = query(&app).unread().unwrap().clone();
        let options = app.export_dialog.take().unwrap().options();
        scroll_to_row(&mut app, 900);
        let changes = DbError::OnlyOnce(OnlyOnce::ChangesSomething);
        let _ = app.update(done(tab, Err(changes)));
        let mut job = ExportJob {
            sql: ran.sql,
            database: ran.database,
            format: export::Format::Csv,
            options,
            path: Some("t.csv".into()),
            line_break: true,
            written: Arc::default(),
            stop: Arc::default(),
        };
        let to = |job: &ExportJob| Message::ExportTo {
            tab,
            job: Some(Box::new(job.clone())),
        };
        let _ = app.update(to(&job));
        assert_eq!(
            app.toasts.last().unwrap().body,
            "There are more rows, but the query changes something, so it can't run again to \
             get them."
        );
        job.sql = script(Dialect::MySql, "SELECT 2");
        let _ = app.update(to(&job));
        let body = &app.toasts.last().unwrap().body;
        assert_eq!(body, "The tab shows another result now.");

        // The rows of a table are kept when a load of others fails.
        let (mut app, tab) = table_tab("", 2);
        job.sql = query(&app).unread().unwrap().sql.clone();
        app.reload_data(tab);
        let conn = app.tab(tab).unwrap().conn;
        let gone = Response::Connected(conn, Err("gone".into()));
        let _ = app.update(Message::Worker(gone));
        connected(&mut app, conn, DriverKind::MariaDb);
        let _ = app.update(Message::ExportTo {
            tab,
            job: Some(Box::new(job)),
        });
        let body = &app.toasts.last().unwrap().body;
        assert_eq!(body, "The tab shows another result now.");
    }
}
