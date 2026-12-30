//! The SQL editor: running SQL under the connection's mode.

use super::completion::Typed;
use super::*;
use datadam_core::domain::ServerError;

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
            self.follow_typing(tab, typed);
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
                    result: Err(e.into()),
                    lost_session: false,
                    in_transaction: None,
                    session_database: None,
                    goes_on: true,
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
        let ran = Ran::new(dialect, &sql, database.clone());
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
        let Some((conn, not_on_new)) = self.can_ask_again(tab) else {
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
            not_on_new,
            first: Arc::default(),
            after,
        });
    }

    /// Whether the query of a tab can run again where it ran. Never connects
    /// for it. Gives the connection, and what `elsewhere_on_new_session` says.
    pub(super) fn can_ask_again(&self, tab: TabId) -> Option<(ConnId, Option<String>)> {
        let t = self.tab(tab)?;
        let TabKind::Sql(s) = &t.kind else {
            return None;
        };
        let same = !s.query.running
            && s.ending.is_none()
            && self.conns.get(&t.conn).is_some_and(ConnState::is_connected)
            && !s.query.shows_other_than(self.settings_number(t.conn));
        let database = s.query.ran.as_ref()?.database.as_ref();
        same.then(|| {
            let not_on_new = match database {
                Some(_) => None,
                None => self.elsewhere_on_new_session(tab),
            };
            (t.conn, not_on_new)
        })
    }

    /// The answer to [`Self::load_more_rows`]. `goes_on`: the rows that were
    /// there are still the first ones.
    pub(super) fn more_rows(
        &mut self,
        tab: TabId,
        result: Result<Vec<ResultSet>, ServerError>,
        goes_on: bool,
    ) {
        let Some(q) = self.tab_mut(tab).and_then(|t| t.kind.query_mut()) else {
            return;
        };
        q.running = false;
        q.doing = Doing::Run;
        match result {
            Ok(sets) => {
                let selection = q.selection.filter(|_| goes_on);
                q.set_results(sets);
                q.selection = selection;
            }
            Err(e) => {
                // What is there stays, and it is not asked again and again.
                if let Some(ran) = &mut q.ran {
                    ran.give_up();
                }
                self.log(format!("Could not load more rows: {e}"));
                self.toast(ToastKind::Error, "Could not load more rows", e.message);
                return;
            }
        }
        if !goes_on {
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
    use datadam_core::domain::Cell;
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

    #[test]
    fn a_function_that_changes_something_is_not_asked_again() {
        for (driver, grows) in [(DriverKind::MariaDb, true), (DriverKind::Postgres, false)] {
            let mut app = app();
            let cfg = ConnectionConfig::new(driver);
            let conn = cfg.id;
            app.config.upsert(cfg);
            let _ = app.update(Message::Do(Action::OpenSql {
                conn,
                database: None,
                sql: String::new(),
            }));
            let tab = app.active_tab.unwrap();
            app.start_run(tab, conn, None, "SELECT nextval('s')".into());
            let page = ResultSet {
                truncated: true,
                ..set(FIRST_ROWS)
            };
            let _ = app.update(done(tab, Ok(vec![page])));
            assert_eq!(query(&app).grows(), grows, "{driver:?}");
        }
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
        app.start_run(tab, conn, None, "SELECT 1".into());
        let first = query(&app).first.clone().expect("a run");
        (app, tab, first)
    }

    fn query(app: &App) -> &QueryState {
        app.tabs[0].kind.query().unwrap()
    }

    fn done(tab: TabId, result: Result<Vec<ResultSet>, ServerError>) -> Message {
        Message::Worker(Response::QueryDone {
            tab,
            sql: "SELECT 1".into(),
            result,
            lost_session: false,
            in_transaction: None,
            session_database: None,
            goes_on: true,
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
        let _ = app.update(done(tab, Err("gone".into())));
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
        if let Message::Worker(Response::QueryDone { goes_on, .. }) = &mut answer {
            *goes_on = false;
        }
        let _ = app.update(answer);
        assert_eq!(app.toasts.last().unwrap().title, "The rows changed place");
    }

    #[test]
    fn a_failure_to_get_more_keeps_what_is_there() {
        let (mut app, tab) = first_page();
        scroll_to_row(&mut app, 900);
        let _ = app.update(done(tab, Err("gone".into())));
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
            copy: Some(1),
            result: Ok(Exported {
                rows: 5000,
                path: None,
                text: "id".into(),
                chars: 2,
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
}
