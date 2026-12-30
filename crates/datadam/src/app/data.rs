//! The data viewer: filter, order and limit, and editing, adding and deleting
//! rows.

use super::*;

impl App {
    pub(super) fn set_filter(&mut self, tab: TabId, v: String) -> Task<Message> {
        if let Some(Tab {
            kind: TabKind::Data(d),
            ..
        }) = self.tab_mut(tab)
        {
            d.filter = v;
        }
        Task::none()
    }

    pub(super) fn set_order_by(&mut self, tab: TabId, v: String) -> Task<Message> {
        if let Some(Tab {
            kind: TabKind::Data(d),
            ..
        }) = self.tab_mut(tab)
        {
            d.order_by = v;
            d.sort = None;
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

    /// Whether rows of a data tab can be edited, or why not.
    pub fn rows_editable(&self, tab: TabId) -> Result<(), String> {
        let t = self.tab(tab).ok_or_else(String::new)?;
        let TabKind::Data(d) = &t.kind else {
            return Err(String::new());
        };
        rows::check_mode(self.mode(t.conn))?;
        d.key_columns().map(|_| ())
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
                d.filter = filter;
                self.active_tab = Some(id);
                self.handle_action(Action::ReloadData(id));
            } else {
                self.active_tab = Some(id);
            }
            return;
        }
        let (database_name, table_name) = (database.clone(), table.clone());
        let id = self.open_tab(
            conn,
            format!("{database}.{table}"),
            TabKind::Data(DataTab {
                database,
                table,
                filter: filter.unwrap_or_default(),
                loaded_filter: String::new(),
                order_by: String::new(),
                sort: None,
                limit: DEFAULT_DATA_LIMIT.to_string(),
                query: QueryState::default(),
                structure: Load::Loading,
            }),
        );
        self.dispatch(
            conn,
            Request::LoadStructure {
                conn,
                tab: id,
                database: database_name,
                table: table_name,
            },
        );
        self.handle_action(Action::ReloadData(id));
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
        if self.rows_editable(tab).is_err() {
            return;
        }
        let Some(columns) = d.columns() else {
            return;
        };
        let cautious = self
            .mode(conn)
            .confirms_writes()
            .then(|| self.conn_name(conn));
        let editor = RowEditor::new(
            tab,
            d.database.clone(),
            d.table.clone(),
            self.dialect(conn),
            columns,
            mode,
        )
        .with_caution(cautious);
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
