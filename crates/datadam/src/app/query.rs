//! The SQL editor: running SQL under the connection's mode.

use super::completion::Typed;
use super::*;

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
            if s.is_filling() {
                // The next piece goes in where the cursor is, so that stays there.
                if matches!(action, text_editor::Action::Scroll { .. }) {
                    s.editor.perform(action);
                }
                return Task::none();
            }
            let typed = Typed::by(&action);
            let fill = s.history.perform(&mut s.editor, action);
            self.edited(tab, fill);
            self.follow_typing(tab, typed);
        }
        Task::none()
    }

    /// After an edit in the SQL editor: `fill` is what is not in there yet.
    pub(super) fn edited(&mut self, tab: TabId, fill: Option<Fill>) {
        if let Some(TabKind::Sql(s)) = self.tab_mut(tab).map(|t| &mut t.kind) {
            s.fill = fill.map(Box::new);
            if let Some(old) = s.history.old.take() {
                self.worker.free(old);
            }
            self.keep_filling(FillTarget::Sql(tab));
        }
    }

    /// More goes in with the next message. An editor that has to be laid out first
    /// asks for it itself: see [`ui::fill::filling`].
    pub(super) fn keep_filling(&mut self, target: FillTarget) {
        let fill = match target {
            FillTarget::Sql(tab) => match self.tab(tab).map(|t| &t.kind) {
                Some(TabKind::Sql(s)) => s.fill.as_deref(),
                _ => None,
            },
            FillTarget::Ddl(tab) => match self.tab(tab).map(|t| &t.kind) {
                Some(TabKind::Structure(s)) => s.ddl_fill.as_ref(),
                _ => None,
            },
            FillTarget::RowField(i) => {
                let next = self.row_editor.as_ref().and_then(RowEditor::next_fill);
                next.filter(|(next, _)| *next == i).map(|(_, fill)| fill)
            }
        };
        if let Some(fill) = fill.filter(|fill| !fill.waits()) {
            let go_on = Message::GoOnFilling(target, fill.id().clone());
            self.tasks.push(Task::done(go_on));
        }
    }

    pub(super) fn go_on_filling(&mut self, target: FillTarget, id: &Id) -> Task<Message> {
        match target {
            FillTarget::Sql(tab) => {
                if let Some(TabKind::Sql(s)) = self.tab_mut(tab).map(|t| &mut t.kind)
                    && let Some(fill) = &mut s.fill
                {
                    if fill.id() != id {
                        return Task::none();
                    }
                    if fill.go_on(&mut s.editor) {
                        s.fill = None;
                    }
                }
            }
            FillTarget::Ddl(tab) => {
                if let Some(TabKind::Structure(s)) = self.tab_mut(tab).map(|t| &mut t.kind)
                    && let Some(fill) = &mut s.ddl_fill
                {
                    if fill.id() != id {
                        return Task::none();
                    }
                    if fill.go_on(&mut s.ddl) {
                        s.ddl_fill = None;
                    }
                }
            }
            FillTarget::RowField(i) => {
                // It says itself which field is next.
                return self.row_editor_message(RowEditorMessage::GoOnFilling(i, id.clone()));
            }
        }
        self.keep_filling(target);
        Task::none()
    }

    pub(super) fn undo_edit(&mut self, tab: TabId, redo: bool) -> Task<Message> {
        if let Some(Tab {
            kind: TabKind::Sql(s),
            ..
        }) = self.tab_mut(tab)
        {
            if s.is_filling() {
                return Task::none();
            }
            let fill = if redo {
                s.history.redo(&mut s.editor)
            } else {
                s.history.undo(&mut s.editor)
            };
            self.edited(tab, fill);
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
        self.analyses += 1;
        let (number, since) = (self.analyses, self.motion.now);
        let Some(TabKind::Sql(s)) = self.tab_mut(tab).map(|t| &mut t.kind) else {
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
            let why = "Datadam is about to close.";
            self.log(format!("Nothing was run: {why}"));
            self.toast(ToastKind::Error, "Nothing was run", why);
        }
        closing
    }

    /// The answer to what [`Self::run_sql`] asked.
    pub(super) fn analysed(&mut self, tab: TabId, number: u64, found: Result<Analysis, String>) {
        let Some(TabKind::Sql(s)) = self.tab_mut(tab).map(|t| &mut t.kind) else {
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
            let label = self.tab(tab).map(|t| self.tab_label(t));
            let label = label.unwrap_or_default();
            self.log(format!("[{label}] Nothing was run: {why}"));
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
            let label = self.tab(tab).map(|t| self.tab_label(t));
            self.log(format!("[{}] {why}", label.unwrap_or_default()));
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
        let discards = self.confirm_discard.is_some();
        if password || discards || (decisions.asks_in(mode) && self.modal_open()) {
            return;
        }
        let Some(TabKind::Sql(s)) = self.tab_mut(tab).map(|t| &mut t.kind) else {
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
        let ran = Ran::new(&sql, database.clone());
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
            && !s.is_analysing()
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
                    ran.give_up();
                }
                self.log(format!("Could not load more rows: {e}"));
                self.toast(ToastKind::Error, "Could not load more rows", e.message);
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
    use datadam_core::domain::ServerError;
    use datadam_core::testing::{failure, script};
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
            let sql = script(driver.dialect(), "SELECT nextval('s')");
            app.start_run(tab, conn, None, sql);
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
        app.start_run(tab, conn, None, script(Dialect::MySql, "SELECT 1"));
        let first = query(&app).first.clone().expect("a run");
        (app, tab, first)
    }

    fn query(app: &App) -> &QueryState {
        app.tabs[0].kind.query().unwrap()
    }

    fn done(tab: TabId, result: Result<Vec<ResultSet>, ServerError>) -> Message {
        Message::Worker(Response::QueryDone {
            tab,
            sql: script(Dialect::MySql, "SELECT 1"),
            result: result
                .map(Into::into)
                .map_err(|e| failure(&script(Dialect::MySql, "SELECT 1"), e)),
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
            sql: script(Dialect::MySql, "SELECT 1"),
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
