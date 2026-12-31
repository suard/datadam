//! The SQL editor: running SQL under the connection's mode.

use super::completion::Typed;
use super::*;
use datadam_core::error::{DbError, OnlyOnce};

/// Decides which SQL to run (like DBeaver):
/// selection > statement under the cursor > everything (for a script).
pub(super) fn sql_to_run(
    dialect: Dialect,
    editor: &text_editor::Content,
    script: bool,
) -> Option<String> {
    let text = editor.text();
    let picked = if script {
        text
    } else if let Some(selection) = editor.selection().filter(|s| !s.trim().is_empty()) {
        selection
    } else {
        let range = sql::statement_at(dialect, &text, cursor_offset(editor))?;
        text[range].to_string()
    };
    // Run nothing if there are only comments or whitespace.
    if sql::split_statements(dialect, &picked).is_empty() {
        return None;
    }
    Some(picked.trim().to_string())
}

/// Byte offset of the editor cursor in `editor.text()`.
pub(super) fn cursor_offset(editor: &text_editor::Content) -> usize {
    edit_history::offset_of(editor, editor.cursor().position)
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

const SESSION_CLOSED: &str = "The session that these rows came from was closed, so nothing was \
                              loaded. Run the query again.";

impl App {
    pub(super) fn editor_action(
        &mut self,
        tab: TabId,
        action: text_editor::Action,
    ) -> Task<Message> {
        if let Some(Tab {
            kind: TabKind::Sql(s),
            ..
        }) = self.tab_mut(tab)
        {
            let typed = Typed::by(&action);
            s.history.perform(&mut s.editor, action);
            self.follow_typing(tab.into(), typed);
        }
        Task::none()
    }

    pub(super) fn undo_edit(&mut self, tab: TabId, redo: bool) -> Task<Message> {
        if let Some(Tab {
            kind: TabKind::Sql(s),
            ..
        }) = self.tab_mut(tab)
        {
            if redo {
                s.history.redo(&mut s.editor);
            } else {
                s.history.undo(&mut s.editor);
            }
        }
        self.completion = None;
        Task::none()
    }

    pub(super) fn set_database(&mut self, tab: TabId, choice: DbChoice) -> Task<Message> {
        if let Some(Tab {
            kind: TabKind::Sql(s),
            ..
        }) = self.tab_mut(tab)
        {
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
        if let Some(Tab {
            kind: TabKind::Sql(s),
            ..
        }) = self.tab_mut(tab)
        {
            s.split.resize(e.split, e.ratio);
        }
        Task::none()
    }

    pub(super) fn run_sql(&mut self, tab: TabId, script: bool) -> Task<Message> {
        self.completion = None;
        let Some(conn) = self.tab(tab).map(|t| t.conn) else {
            return Task::none();
        };
        let dialect = self.dialect(conn);
        let Some(t) = self.tab_mut(tab) else {
            return Task::none();
        };
        let TabKind::Sql(s) = &mut t.kind else {
            return Task::none();
        };
        if s.query.running {
            return Task::none();
        }
        let Some(sql) = sql_to_run(dialect, &s.editor, script) else {
            return Task::none();
        };
        let database = s.database.clone();
        match decide_run(dialect, self.mode(conn), &sql) {
            RunDecision::Refuse { statement } => {
                // Refuse the whole run: nothing is sent to the server.
                if let Some(TabKind::Sql(s)) = self.tab_mut(tab).map(|t| &mut t.kind) {
                    s.query.start();
                }
                let e = format!(
                    "Connection is read only; nothing was run. This statement may change data: {}",
                    one_line(&statement, 120)
                );
                self.handle_response(Response::QueryDone {
                    tab,
                    sql,
                    result: Err(DbError::Other(e)),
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
                self.animate(300);
            }
            RunDecision::Run => self.start_run(tab, conn, database, sql),
        }
        Task::none()
    }

    pub(super) fn start_run(
        &mut self,
        tab: TabId,
        conn: ConnId,
        database: Option<String>,
        sql: String,
    ) {
        let (dialect, mode) = (self.dialect(conn), self.mode(conn));
        let server = self.server(conn);
        let not_on_new = match database {
            Some(_) => None,
            None => self.elsewhere_on_new_session(tab),
        };
        let settings = self.settings_number(conn);
        let Some(TabKind::Sql(s)) = self.tab_mut(tab).map(|t| &mut t.kind) else {
            return;
        };
        if s.query.running || s.ending.is_some() {
            return;
        }
        s.query.start();
        s.query.asked_with = settings;
        let first = Arc::new(FirstRows::default());
        s.query.first = Some(first.clone());
        let ran = Ran::new(server, &sql, database.clone());
        let max_rows = ran.rows;
        s.query.ran = Some(ran);
        let begin = s.tx.begins_before(dialect, s.commit_mode, mode, &sql);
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
        if let Some(q) = self.tab_mut(tab).and_then(|t| t.kind.query_mut()) {
            q.start_beside(Doing::More);
            q.ran = Some(ran.clone());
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
        });
    }

    /// When this error says that the query never runs again, the next copy or
    /// export takes the loaded rows, and says why.
    pub(super) fn remember_refusal(&mut self, tab: TabId, error: &DbError) {
        let query = self.tab_mut(tab).and_then(|t| t.kind.query_mut());
        if let (DbError::OnlyOnce(why), Some(ran)) = (error, query.and_then(|q| q.ran.as_mut())) {
            ran.refuse(why.clone());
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
        if query.running || sql_tab.is_some_and(|s| s.ending.is_some()) {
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
    pub(super) fn more_rows(&mut self, tab: TabId, result: Result<Vec<ResultSet>, DbError>) {
        let Some(q) = self.tab_mut(tab).and_then(|t| t.kind.query_mut()) else {
            return;
        };
        q.running = false;
        q.doing = Doing::Run;
        let same = match result {
            Ok(sets) => {
                let starts_same = goes_on(&q.results, &sets);
                let selection = q.selection.filter(|_| starts_same);
                q.set_results(sets);
                q.selection = selection;
                starts_same
            }
            Err(e) => {
                // What is there stays, and it is not asked again and again.
                if let Some(ran) = &mut q.ran {
                    ran.stop_growing();
                }
                self.remember_refusal(tab, &e);
                self.log(format!("Could not load more rows: {e}"));
                self.toast(ToastKind::Error, "Could not load more rows", e.to_string());
                return;
            }
        };
        if !same {
            self.toast(
                ToastKind::Info,
                "The rows changed place",
                "The server gave them in another order, or they were changed. ORDER BY a key keeps them in place.",
            );
        }
    }

    /// What to tell when the server closed the session of a tab without a
    /// chosen database. A new one starts in the database from the settings;
    /// `None` when that is what the bar shows, so nothing changes.
    fn elsewhere_on_new_session(&self, tab: TabId) -> Option<String> {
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
        let now = match in_settings {
            Some(database) => format!("it is back in {database}"),
            None => "it is in no database now".into(),
        };
        Some(format!(
            "The server closed this tab's session, so {now}. Nothing was run; run it again."
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use datadam_core::usecase::paging::FIRST_ROWS;

    fn set(rows: usize) -> ResultSet {
        let column = |name: &str| ColumnMeta {
            name: name.into(),
            type_name: "INT".into(),
            origin: None,
        };
        ResultSet {
            columns: vec![column("id")],
            rows: (0..rows).map(|n| vec![Cell::Text(n.to_string())]).collect(),
            ..ResultSet::default()
        }
    }

    /// An app with the first rows of `sql` in its tab.
    fn first_rows_of(driver: DriverKind, database: Option<&str>, sql: &str) -> (App, TabId) {
        let mut app = App::new(datadam_core::testing::ports());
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
        app.start_run(tab, conn, database, sql.into());
        let _ = app.update(done(tab, Ok(vec![first_of_more()])));
        (app, tab)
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
        let mut app = App::new(datadam_core::testing::ports());
        let cfg = ConnectionConfig::new(DriverKind::MySql);
        let conn = cfg.id;
        app.config.upsert(cfg);
        let _ = app.update(Message::Do(Action::OpenSql {
            conn,
            database: None,
            sql: String::new(),
        }));
        let tab = app.active_tab.unwrap();
        app.start_run(tab, conn, None, "SELECT any_value(a) FROM t".into());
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
        let mut app = App::new(datadam_core::testing::ports());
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
        app.start_run(tab, conn, None, "SELECT 1".into());
        let first = query(&app).first.clone().expect("a run");
        (app, tab, first)
    }

    fn query(app: &App) -> &QueryState {
        app.tabs[0].kind.query().unwrap()
    }

    fn done(tab: TabId, result: Result<Vec<ResultSet>, DbError>) -> Message {
        Message::Worker(Response::QueryDone {
            tab,
            sql: "SELECT 1".into(),
            result,
            lost_session: false,
            in_transaction: None,
            session_database: None,
        })
    }

    fn offer(first: &FirstRows, rows: usize) {
        let set = set(rows);
        first.offer(Instant::now(), &set.columns, &set.rows);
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
        let mut other = set(2500);
        other.rows.reverse();
        let _ = app.update(done(tab, Ok(vec![other])));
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
            sql: "SELECT 1".into(),
            result: Ok(Exported {
                rows: 5000,
                path: None,
                text: "id".into(),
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
        Message::Worker(Response::QueryDone {
            tab,
            sql: sql.into(),
            result: Ok(vec![set(rows)]),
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
            assert_eq!(query(&app).unread().unwrap().sql, sql);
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
            sql: String::new(),
            result: Err(DbError::Other("the disk is full".into())),
            lost_session: false,
            in_transaction: None,
        }));
        let q = query(&app);
        assert!(q.running && matches!(q.doing, Doing::Reload { .. }));
    }

    /// What the screen says of an export at some times, in milliseconds, with
    /// the rows that are written by then.
    fn progress_of_export(animations: bool, at: &[(u64, u64)]) -> Vec<(f32, u64)> {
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
                Doing::Export(e) => (e.seconds(), e.rows),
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
        let shown = [
            (0.0, 0),
            (0.5, 0),
            (0.5, 10_000),
            (0.5, 20_000),
            (1.0, 40_000),
            (1.0, 70_000),
            (1.5, 100_000),
        ];
        assert_eq!(progress_of_export(true, &at), shown);
    }

    #[test]
    fn the_rows_of_an_export_change_twice_a_second_without_animations() {
        let at = [(500, 40_000), (750, 90_000), (1000, 100_000)];
        let shown = [(0.5, 40_000), (0.5, 40_000), (1.0, 100_000)];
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
            sql: sql.into(),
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
                written: Arc::default(),
                stop: Arc::default(),
            };
            let job = Some(Box::new(job));
            let _ = app.update(Message::ExportTo { tab, job });
        }
        assert!(matches!(query(app).doing, Doing::Export(_)));
        let _ = app.update(Message::Worker(Response::Exported {
            tab,
            sql: "SELECT id FROM groot".into(),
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
        job.sql = "SELECT 2".into();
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
