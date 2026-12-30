//! The data viewer: filter, order and limit, and editing, adding and deleting
//! rows.

use super::completion::Typed;
use super::*;

/// Says that what is shown can be from another server than the connection
/// with this name has now.
pub fn loaded_before(name: &str) -> String {
    format!("Loaded before the settings of {name} changed")
}

/// Why rows can't be changed then.
pub fn outdated_reason(name: &str) -> String {
    format!("{}; refresh first", loaded_before(name))
}

impl App {
    pub(super) fn edit_clause(
        &mut self,
        tab: TabId,
        clause: Clause,
        edit: ClauseEdit,
    ) -> Task<Message> {
        let Some(dialect) = self.tab(tab).map(|t| self.dialect(t.conn)) else {
            return Task::none();
        };
        let Some(Tab {
            kind: TabKind::Data(d),
            ..
        }) = self.tab_mut(tab)
        else {
            return Task::none();
        };
        let typed = match &edit {
            ClauseEdit::Do(action) => Typed::by(action),
            ClauseEdit::Undo | ClauseEdit::Redo => Typed::Other,
        };
        let done = d.change(clause, |text| text.edit(dialect, edit));
        // Before the first letter, so that the names are there by then.
        self.load_names(tab);
        let clause = Some(clause);
        self.follow_typing(TypedIn { tab, clause }, typed);
        if !done {
            self.toast(
                ToastKind::Error,
                "Nothing was pasted",
                "This field has one line, and there a comment or a text of more lines would mean \
                 something else.",
            );
        }
        Task::none()
    }

    pub(super) fn set_limit(&mut self, tab: TabId, v: String) -> Task<Message> {
        if let Some(Tab {
            kind: TabKind::Data(d),
            ..
        }) = self.tab_mut(tab)
        {
            d.limit = digits(v);
        }
        Task::none()
    }

    pub(super) fn row_editor_message(&mut self, msg: RowEditorMessage) -> Task<Message> {
        let Some(editor) = &mut self.row_editor else {
            return Task::none();
        };
        let had_picker = editor.picker().is_some();
        let action = editor.update(msg);
        if !had_picker && editor.picker().is_some() {
            editor.picker_opened = Some(self.motion.now);
            self.animate(260);
        }
        let Some(editor) = &mut self.row_editor else {
            return Task::none();
        };
        match action {
            RowEditorAction::None => {}
            RowEditorAction::Cancel => self.row_editor = None,
            RowEditorAction::Save(edit) => {
                let tab = editor.tab;
                if let Some(conn) = self.tab(tab).map(|t| t.conn) {
                    self.dispatch(conn, Request::ApplyEdit { conn, tab, edit });
                }
            }
        }
        Task::none()
    }

    pub(super) fn delete_confirmed(&mut self) -> Task<Message> {
        if let Some((tab, key, _)) = &self.confirm_delete
            && !self.deleting
            && let Some(t) = self.tab(*tab)
            && let TabKind::Data(d) = &t.kind
        {
            let conn = t.conn;
            let edit = datadam_core::domain::RowEdit::Delete {
                database: d.database.clone(),
                table: d.table.clone(),
                key: key.clone(),
            };
            let tab = *tab;
            self.deleting = true;
            self.dispatch(conn, Request::ApplyEdit { conn, tab, edit });
        }
        Task::none()
    }

    pub(super) fn delete_cancelled(&mut self) -> Task<Message> {
        if !self.deleting {
            self.confirm_delete = None;
        }
        Task::none()
    }

    /// Whether the rows of a tab are from before settings that need a new
    /// session: they can be from another server, and a change of a row in a
    /// data tab could end up there.
    pub fn rows_outdated(&self, tab: TabId) -> bool {
        self.tab(tab).is_some_and(|t| {
            let settings = self.settings_number(t.conn);
            match &t.kind {
                TabKind::Data(d) => d.is_outdated(settings),
                TabKind::Sql(s) => s.query.shows_other_than(settings),
                TabKind::Relations(r) => r.loaded_with != settings,
                TabKind::Structure(_) => false,
            }
        })
    }

    /// Whether rows of a data tab can be edited, or why not.
    pub fn rows_editable(&self, tab: TabId) -> Result<(), String> {
        let t = self.tab(tab).ok_or_else(String::new)?;
        let TabKind::Data(d) = &t.kind else {
            return Err(String::new());
        };
        rows::check_mode(self.mode(t.conn))?;
        if self.rows_outdated(tab) {
            return Err(outdated_reason(&self.conn_name(t.conn)));
        }
        d.key_columns().map(|_| ())
    }

    /// Whether rows of a data tab can be changed now. Not while other rows are
    /// on their way: they are pointed out by their place in the grid.
    pub fn can_change_rows(&self, tab: TabId) -> bool {
        self.rows_editable(tab).is_ok() && self.data_tab(tab).is_some_and(|d| !d.query.running)
    }

    /// Opens (or shows) a table's data tab; `filter` replaces its WHERE.
    pub(super) fn open_data(
        &mut self,
        conn: ConnId,
        database: String,
        table: String,
        filter: Option<String>,
    ) {
        let existing = self.tabs.iter_mut().find(|t| {
            t.conn == conn
                && matches!(&t.kind, TabKind::Data(d) if d.database == database && d.table == table)
        });
        if let Some(t) = existing {
            let id = t.id;
            if let (Some(filter), TabKind::Data(d)) = (filter, &mut t.kind) {
                d.filter.set(&filter);
                self.active_tab = Some(id);
                self.handle_action(Action::ReloadData(id));
            } else {
                self.active_tab = Some(id);
            }
            return;
        }
        let id = self.open_tab(
            conn,
            format!("{database}.{table}"),
            TabKind::Data(DataTab {
                database,
                table,
                filter: ClauseText::new(&filter.unwrap_or_default()),
                loaded_filter: String::new(),
                loaded_order_by: String::new(),
                loaded_limit: String::new(),
                load_again: false,
                order_by: ClauseText::new(""),
                sort: None,
                limit: DEFAULT_DATA_LIMIT.to_string(),
                query: QueryState::default(),
                structure: Load::Idle,
            }),
        );
        self.handle_action(Action::ReloadData(id));
    }

    /// Asks for the rows of a data tab again, and for the structure when that
    /// is not there or can be from another server: rows are changed by the key
    /// that it gives. While a load is running, it waits for that one.
    pub(super) fn reload_data(&mut self, tab: TabId) {
        let Some(conn) = self.tab(tab).map(|t| t.conn) else {
            return;
        };
        let mode = self.mode(conn);
        let settings = self.settings_number(conn);
        let Some(Tab {
            kind: TabKind::Data(d),
            ..
        }) = self.tab_mut(tab)
        else {
            return;
        };
        d.load_again = d.query.running;
        if d.query.running {
            return;
        }
        let (database, table) = (d.database.clone(), d.table.clone());
        let structure = (d.is_outdated(settings)
            || matches!(d.structure, Load::Idle | Load::Failed(_)))
        .then(|| {
            d.structure = Load::Loading;
            Request::LoadStructure {
                conn,
                tab,
                database: database.clone(),
                table: table.clone(),
            }
        });
        d.query.asked_with = settings;
        let doing = d.next_load();
        d.query.start();
        d.query.doing = doing;
        d.loaded_filter = d.filter.text();
        d.loaded_order_by = d.order_by.text();
        d.loaded_limit = d.limit.clone();
        let rows = Request::SelectTable {
            conn,
            tab,
            database,
            table,
            filter: d.loaded_filter.clone(),
            order_by: d.order_by.text(),
            limit: parse_limit(&d.limit, DEFAULT_DATA_LIMIT),
            mode,
        };
        if self.completion.as_ref().is_some_and(|c| c.at.tab == tab) {
            self.completion = None;
        }
        for request in structure.into_iter().chain([rows]) {
            self.dispatch(conn, request);
        }
    }

    /// Uses the structure of a table, unless it was asked for with older
    /// settings: a data tab needs that of the server its rows are from.
    pub(super) fn structure_answered(
        &mut self,
        conn: ConnId,
        asked_with: u64,
        response: Response,
    ) -> Task<Message> {
        let for_rows =
            matches!(&response, Response::Structure(tab, _) if self.data_tab(*tab).is_some());
        if for_rows && asked_with != self.settings_number(conn) {
            return Task::none();
        }
        self.on_response(response)
    }

    /// Text for the context menu of a result cell: (value, row as TSV).
    pub fn data_tab(&self, tab: TabId) -> Option<&DataTab> {
        match &self.tab(tab)?.kind {
            TabKind::Data(d) => Some(d),
            _ => None,
        }
    }

    pub(super) fn open_row_editor(&mut self, tab: TabId, mode: Mode) {
        let Some(t) = self.tab(tab) else { return };
        let conn = t.conn;
        let TabKind::Data(d) = &t.kind else { return };
        if !self.can_change_rows(tab) {
            return;
        }
        let Some(columns) = d.columns() else {
            return;
        };
        let editor = RowEditor::new(
            tab,
            d.database.clone(),
            d.table.clone(),
            self.dialect(conn),
            columns,
            mode,
        )
        .with_caution(self.mode(conn).confirms_writes());
        if let Some(key) = editor.fetch_key() {
            let req = Request::FetchRow {
                conn,
                tab,
                database: d.database.clone(),
                table: d.table.clone(),
                key: key.clone(),
            };
            self.dispatch(conn, req);
        }
        self.row_editor = Some(editor);
        self.row_editor_opened = Some(self.motion.now);
        self.menu = None;
        self.animate(400);
    }
}
