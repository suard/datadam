//! The SQL editor: running SQL under the connection's mode.

use super::completion::Typed;
use super::*;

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

    pub(super) fn set_max_rows(&mut self, tab: TabId, v: String) -> Task<Message> {
        if let Some(Tab {
            kind: TabKind::Sql(s),
            ..
        }) = self.tab_mut(tab)
        {
            s.max_rows = digits(v);
        }
        Task::none()
    }

    pub(super) fn run_confirmed(&mut self) -> Task<Message> {
        if let Some(p) = self.confirm_run.take() {
            self.start_run(p.tab, p.conn, p.database, p.sql, p.max_rows);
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
        let max_rows = parse_limit(&s.max_rows, DEFAULT_MAX_ROWS);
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
                });
            }
            RunDecision::Confirm { writes, unbounded } => {
                self.confirm_run = Some(PendingRun {
                    tab,
                    conn,
                    database,
                    sql,
                    max_rows,
                    writes,
                    unbounded,
                    asked: self.motion.now,
                });
                self.animate(300);
            }
            RunDecision::Run => self.start_run(tab, conn, database, sql, max_rows),
        }
        Task::none()
    }

    pub(super) fn start_run(
        &mut self,
        tab: TabId,
        conn: ConnId,
        database: Option<String>,
        sql: String,
        max_rows: usize,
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
        };
        self.dispatch(conn, req);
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
