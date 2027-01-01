//! Opening a saved query in a tab. That never runs it.

use super::*;

/// How old the list of databases is.
pub(in crate::app) enum Loaded {
    Now,
    /// One that is missing in it can be new.
    Before,
    Failed,
}

impl App {
    /// Shows the tab on `conn` that has the query, or puts it in one.
    pub(super) fn open_query(&mut self, query: SavedQuery, conn: ConnId) {
        let Some(config) = self.config.get(conn) else {
            return;
        };
        let dialect = config.driver.dialect();
        let default = config.default_schema();
        let (id, name) = (query.id, query.name.clone());
        let has_it = |t: &&Tab| {
            t.conn == conn
                && matches!(&t.kind, TabKind::Sql(s)
                    if s.saved.as_ref().is_some_and(|saved| saved.id == id))
        };
        let there = self.tabs.iter().find(has_it).map(|t| t.id);
        let tab = match there {
            Some(tab) => {
                self.show_tab(tab);
                if let Some(t) = self.tab_mut(tab) {
                    t.unseen = false;
                }
                tab
            }
            None => {
                let database = if query.driver.dialect() == dialect {
                    query.database.clone()
                } else {
                    self.toast(
                        ToastKind::Info,
                        "Made for another kind of server",
                        format!(
                            "{name} was saved for {}. Its SQL may not work on {}.",
                            query.driver.label(),
                            config_label(&self.config, conn),
                        ),
                    );
                    default.clone()
                };
                self.put_query(query, conn, database, default)
            }
        };
        self.pane = ActivePane::Editor;
        self.completion = None;
        // Before a question for the password, which then gets the keyboard.
        self.tasks.push(operation::focus(ui::tabs::editor_id(tab)));
        self.start_connect(conn);
        self.load_names_for_tabs(conn);
        self.check_databases(conn, Loaded::Before);
        self.change_query(QueryChange::Opened { id }, vec![], Sending::Opened(name));
    }

    /// In the tab in view when nothing was done with that, else in a new one.
    fn put_query(
        &mut self,
        query: SavedQuery,
        conn: ConnId,
        database: Option<String>,
        default: Option<String>,
    ) -> TabId {
        // Another kind of server has the default of its connection: not one to miss.
        let of_query = database.clone().filter(|_| database == query.database);
        let mut sql = SqlTab::new(database.clone(), query.sql.clone());
        let title = query.name.clone();
        sql.saved = Some(SavedIn::new(query, conn, database, default));
        let unused = self.active_tab.filter(|id| self.is_unused(*id, conn));
        let tab = match unused.and_then(|id| self.tab_mut(id)) {
            Some(t) => {
                if let TabKind::Sql(old) = &t.kind {
                    sql.commit_mode = old.commit_mode;
                    sql.split = old.split.clone();
                }
                t.title = title;
                t.kind = TabKind::Sql(sql);
                t.id
            }
            None => self.open_tab(conn, title, TabKind::Sql(sql)),
        };
        if let Some(database) = of_query {
            self.queries.unchecked.push((tab, database));
        }
        tab
    }

    /// An SQL tab of this connection without text, results or a transaction, also
    /// none that undo would bring back, and whose session is not somewhere else.
    fn is_unused(&self, tab: TabId, conn: ConnId) -> bool {
        self.tab(tab).is_some_and(|t| t.conn == conn)
            && self.sql_tab(tab).is_some_and(|s| {
                s.saved.is_none()
                    && s.history.is_untouched()
                    && s.query.results.is_empty()
                    && s.query.error.is_none()
                    && !s.query.running
                    && !s.is_analysing()
                    && !s.tx.open
                    && !s.began
                    && s.ending.is_none()
                    && s.session_database == SessionDatabase::FromSettings
            })
    }

    /// Once the databases of a connection are known: whether those of the queries
    /// that were opened are still there. Until it is connected they are not.
    pub(in crate::app) fn check_databases(&mut self, conn: ConnId, loaded: Loaded) {
        let Some(state) = self.conns.get(&conn).filter(|state| state.is_connected()) else {
            return;
        };
        let names = match &state.databases {
            Load::Loading => return,
            Load::Ready(names) => names.as_slice(),
            Load::Idle | Load::Failed(_) => &[],
        };
        let of_this = |tab: TabId| self.tabs.iter().any(|t| t.id == tab && t.conn == conn);
        let mut unchecked = std::mem::take(&mut self.queries.unchecked);
        let gone: Vec<(TabId, String)> = unchecked
            .extract_if(.., |(tab, _)| of_this(*tab))
            .filter(|(_, database)| !names.contains(database))
            .collect();
        unchecked.retain(|(tab, _)| self.tab(*tab).is_some());
        self.queries.unchecked = unchecked;
        match loaded {
            Loaded::Before if !gone.is_empty() => {
                self.queries.unchecked.extend(gone);
                self.send(Request::ListDatabases(conn));
            }
            // What is chosen stays when the list did not come: the server says what
            // it thinks of it.
            Loaded::Before | Loaded::Failed => {}
            Loaded::Now => {
                for (tab, database) in gone {
                    self.database_is_gone(tab, &database);
                }
            }
        }
    }

    fn database_is_gone(&mut self, tab: TabId, database: &str) {
        let Some(conn) = self.tab(tab).map(|t| t.conn) else {
            return;
        };
        let Some(s) = self.sql_mut(tab) else {
            return;
        };
        // The user chose another one meanwhile.
        if s.database.as_deref() != Some(database) {
            return;
        }
        s.database = None;
        if let Some(saved) = &mut s.saved {
            // That is no change of the query.
            saved.chosen = None;
        }
        let what = match self.dialect(conn) {
            Dialect::MySql => "database",
            Dialect::Postgres => "schema",
        };
        let name = self.conn_name(conn);
        let line = format!("{name} has no {what} {database} any more. None is chosen in the tab.");
        self.log(&line);
        self.toast(ToastKind::Error, format!("The {what} is not there"), line);
        self.load_names(tab);
    }
}

fn config_label(config: &AppConfig, conn: ConnId) -> &'static str {
    config.get(conn).map_or("", |c| c.driver.label())
}
