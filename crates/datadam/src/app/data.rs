//! The data viewer: filter, order and limit, and editing, adding and deleting
//! rows.

use super::clause::Edited;
use super::completion::Typed;
use super::late::maybe_edited;
use super::*;
use crate::ui::row_editor::{Mode, RowEditorAction};
use datadam_core::domain::{Cell, ColumnInfo, RowEdit, TableStructure};

/// What the rows of a table are asked for with.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Asked {
    pub filter: String,
    pub order_by: String,
    pub limit: usize,
}

impl Asked {
    /// Whether it is about the same rows: the server gets the text of a field
    /// without the spaces around it.
    fn is_same(&self, other: &Asked) -> bool {
        self.differs(&other.filter, &other.order_by, other.limit) == Unapplied::default()
    }

    fn differs(&self, filter: &str, order_by: &str, limit: usize) -> Unapplied {
        Unapplied {
            filter: self.filter.trim() != filter.trim(),
            order_by: self.order_by.trim() != order_by.trim(),
            limit: self.limit != limit,
        }
    }
}

/// The fields of a data tab with something else in them than was asked for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Unapplied {
    pub filter: bool,
    pub order_by: bool,
    pub limit: bool,
}

/// What there is to say about the rows of a data tab that do not belong to
/// what the fields above them say.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FromBefore {
    /// The rows for the other filter, order or limit are on their way.
    Loading,
    /// Something was typed, and nobody asked for its rows.
    NotApplied,
    /// A row was changed, or maybe, and they can be from before that.
    Changed,
}

impl FromBefore {
    /// At the rows.
    pub fn note(self) -> &'static str {
        match self {
            FromBefore::Loading => "Rows from before, loading…",
            FromBefore::NotApplied => "Rows from before, press Enter",
            FromBefore::Changed => "Rows may be old, refresh",
        }
    }

    /// About a copy or an export of them.
    pub(super) fn sentence(self) -> &'static str {
        match self {
            FromBefore::Loading => "These rows are from before, the new ones are still loading.",
            FromBefore::NotApplied => "From before what you typed, which is not applied yet.",
            FromBefore::Changed => "These rows may be old: refresh to be sure.",
        }
    }
}

/// What the loads of a data tab are for. The fields can have another text by
/// the time their rows come.
#[derive(Default)]
pub(super) struct Loads {
    /// What the last one is for.
    pub asked: Asked,
    /// The one that the rows are from.
    pub shown: Asked,
    /// One that was asked for while another was running: it comes after that.
    pub again: Option<Asked>,
    /// The last one began while the tab said already that its rows are from
    /// before, so that is no news.
    pub said_before: bool,
    /// A row was changed, or maybe, after those that are shown were read.
    pub changed_since: bool,
    /// The same of the rows that are on their way.
    pub changed_during: bool,
}

pub struct DataTab {
    pub database: String,
    pub table: String,
    pub filter: ClauseText,
    pub(super) loads: Box<Loads>,
    pub order_by: ClauseText,
    /// Column (by name) and direction picked by clicking a header; `None` when
    /// ORDER BY was typed by hand or is empty.
    pub sort: Option<(String, bool)>,
    pub limit: String,
    pub query: QueryState,
    /// Columns and keys, to know whether and how rows can be edited.
    pub structure: Load<TableStructure>,
}

impl DataTab {
    pub fn clause(&self, clause: Clause) -> &ClauseText {
        match clause {
            Clause::Where => &self.filter,
            Clause::OrderBy => &self.order_by,
        }
    }

    /// Changes the text of a field. Another order than that of the header that
    /// was clicked takes its arrow away.
    pub(super) fn change<T>(
        &mut self,
        clause: Clause,
        change: impl FnOnce(&mut ClauseText) -> T,
    ) -> T {
        match clause {
            Clause::Where => change(&mut self.filter),
            Clause::OrderBy => {
                let sorted_by = self
                    .sort
                    .is_some()
                    .then(|| self.order_by.text().to_string());
                let result = change(&mut self.order_by);
                if sorted_by.is_some_and(|before| before != self.order_by.text()) {
                    self.sort = None;
                }
                result
            }
        }
    }

    /// Whether what the tab shows, or waits for, is from before the settings
    /// that have this number: it can be from another server.
    pub(super) fn is_outdated(&self, settings: u64) -> bool {
        let shown = !self.query.results.is_empty();
        self.query.asked_with != settings || (shown && self.query.loaded_with != settings)
    }

    /// Indexes (in the shown result) of the primary key columns, or why rows
    /// of this table can't be edited.
    pub fn key_columns(&self) -> Result<Vec<usize>, String> {
        let structure = match &self.structure {
            Load::Ready(s) => s,
            Load::Failed(e) => {
                return Err(format!("Read-only: loading the structure failed ({e})"));
            }
            Load::Idle | Load::Loading => return Err("Loading structure…".into()),
        };
        let rs = self
            .query
            .selected_result()
            .ok_or_else(|| "Load the data first".to_string())?;
        rows::key_columns(structure, rs)
    }

    pub fn editable(&self) -> bool {
        self.key_columns().is_ok()
    }

    /// Whether it is not known yet if rows can be changed.
    pub fn awaits_key(&self) -> bool {
        matches!(self.structure, Load::Idle | Load::Loading)
            || (self.query.running && self.query.selected_result().is_none())
    }

    /// What a load now does: rows that are shown stay until the new ones come.
    pub(super) fn next_load(&self) -> Doing {
        if self.query.error.is_some() || self.query.selected_result().is_none() {
            return Doing::Load;
        }
        Doing::Reload {
            same: self.loads.asked.is_same(&self.loads.shown),
        }
    }

    /// What is in the fields.
    pub(super) fn typed(&self) -> Asked {
        Asked {
            filter: self.filter.text().to_string(),
            order_by: self.order_by.text().to_string(),
            limit: self.typed_limit(),
        }
    }

    fn typed_limit(&self) -> usize {
        parse_limit(&self.limit, DEFAULT_DATA_LIMIT)
    }

    /// Forgets the load that waits, for another one or for a long paste. Says
    /// whether there was one.
    pub(super) fn forget_load(&mut self) -> bool {
        let again = self.loads.again.take().is_some();
        self.forget_load_of_paste() || again
    }

    pub(super) fn forget_load_of_paste(&mut self) -> bool {
        let filter = self.filter.forget_load();
        self.order_by.forget_load() || filter
    }

    /// What the rows will be from when all that was asked for is there.
    pub(super) fn wanted(&self) -> &Asked {
        let again = self.loads.again.as_ref().filter(|_| self.query.running);
        again.unwrap_or(&self.loads.asked)
    }

    fn has_rows_in_view(&self) -> bool {
        let q = &self.query;
        q.shows_rows() && q.error.is_none() && q.selected_result().is_some()
    }

    /// Which fields were not run yet. None without rows: then there is nothing
    /// to take for the answer.
    pub fn unapplied(&self) -> Unapplied {
        if !self.has_rows_in_view() {
            return Unapplied::default();
        }
        let (filter, order_by) = (self.filter.text(), self.order_by.text());
        self.wanted().differs(filter, order_by, self.typed_limit())
    }

    /// Whether the rows in view are not those of the fields.
    pub fn from_before(&self) -> Option<FromBefore> {
        if self.query.running
            && self.has_rows_in_view()
            && !self.wanted().is_same(&self.loads.shown)
        {
            return Some(FromBefore::Loading);
        }
        if self.unapplied() != Unapplied::default() {
            return Some(FromBefore::NotApplied);
        }
        let changed = self.loads.changed_since && self.has_rows_in_view();
        changed.then_some(FromBefore::Changed)
    }

    /// How much of that note is to be seen. When it is news it comes slowly:
    /// most rows are there before it is, and then it would only flicker.
    pub fn note_shown(&self, motion: Motion) -> f32 {
        if self.loads.said_before || !self.query.running {
            return 1.0;
        }
        motion.linear(self.query.started, 400)
    }

    /// The primary key of a shown row.
    pub fn row_key(&self, row: usize) -> Option<RowKey> {
        let keys = self.key_columns().ok()?;
        rows::row_key(self.query.selected_result()?, &keys, row)
    }

    /// The table's columns, once its structure is loaded.
    pub(super) fn columns(&self) -> Option<&[ColumnInfo]> {
        match &self.structure {
            Load::Ready(s) => Some(&s.columns),
            _ => None,
        }
    }
}

/// Says that what is shown can be from another server than the connection
/// with this name has now.
pub fn loaded_before(name: &str) -> String {
    format!("Loaded before the settings of {name} changed")
}

/// Why rows can't be changed then.
pub fn outdated_reason(name: &str) -> String {
    format!("{}; refresh first", loaded_before(name))
}

/// Whether a request is the change of a row with this number.
pub(super) fn is_edit(request: &Request, change: u64) -> bool {
    matches!(request, Request::ApplyEdit { number, .. } if *number == change)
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
        let Some(d) = self.data_mut(tab) else {
            return Task::none();
        };
        let typed = match &edit {
            ClauseEdit::Do(action) => Typed::by(action),
            ClauseEdit::Undo | ClauseEdit::Redo => Typed::Other,
        };
        if d.clause(clause).is_reading() {
            return Task::none();
        }
        let edited = d.change(clause, |text| text.edit(dialect, edit));
        self.free_old_clauses(tab);
        // Before the first letter, so that the names are there by then.
        self.load_names(tab);
        let at = TypedIn {
            tab,
            clause: Some(clause),
        };
        self.follow_typing(at, typed);
        match edited {
            Edited::Done => {}
            Edited::Refused => self.say_not_pasted(),
            Edited::Long { before, text } => {
                let number = self.next_number();
                if let Some(d) = self.data_mut(tab) {
                    d.change(clause, |text| text.read(number));
                }
                self.send(Request::OneLine {
                    tab,
                    clause,
                    number,
                    dialect,
                    before,
                    text,
                });
            }
        }
        Task::none()
    }

    /// The worker has read a long paste.
    pub(super) fn on_one_line(
        &mut self,
        tab: TabId,
        clause: Clause,
        number: u64,
        line: Result<Option<String>, String>,
    ) {
        let Some(d) = self.data_mut(tab) else {
            return;
        };
        let refused = matches!(line, Ok(None));

        let (line, error) = match line {
            Ok(line) => (line, None),
            Err(e) => (None, Some(e)),
        };
        let pasted = line.is_some();
        let awaited = d.change(clause, |text| text.paste_line(number, line));
        if awaited.is_some() && !pasted {
            // The rows were asked for with this text in the field.
            d.forget_load_of_paste();
        }
        self.free_old_clauses(tab);
        let Some(load) = awaited else {
            return;
        };
        if load && pasted && !self.is_leaving() {
            self.reload_data(tab);
        }
        if refused {
            self.say_not_pasted();
        }
        if let Some(e) = error {
            self.toast(ToastKind::Error, "Nothing was pasted", e);
        }
    }

    fn say_not_pasted(&mut self) {
        self.toast(
            ToastKind::Error,
            "Nothing was pasted",
            "This field has one line, and there a comment or a text of more lines would mean \
             something else.",
        );
    }

    pub(super) fn free_old_clauses(&mut self, tab: TabId) {
        if let Some(d) = self.data_mut(tab) {
            let old = [d.filter.take_old(), d.order_by.take_old()];
            for old in old.into_iter().flatten() {
                self.worker.free(old);
            }
        }
    }

    pub(super) fn set_limit(&mut self, tab: TabId, v: String) -> Task<Message> {
        if let Some(d) = self.data_mut(tab) {
            d.limit = digits(v);
        }
        Task::none()
    }

    pub(super) fn row_editor_message(&mut self, msg: RowEditorMessage) -> Task<Message> {
        let Some(editor) = &mut self.row_editor else {
            return Task::none();
        };
        let before = editor.next_fill().map(|(_, fill)| fill.id().clone());
        let goes_on =
            matches!(&msg, RowEditorMessage::GoOnFilling(_, id) if Some(id) == before.as_ref());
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
            RowEditorAction::Cancel => self.close_row_editor(),
            RowEditorAction::Save(edit) => {
                let tab = editor.tab;
                self.last_number += 1;
                let number = self.last_number;
                editor.save_number = number;
                if let Some(conn) = self.tab(tab).map(|t| t.conn) {
                    let request = Request::ApplyEdit {
                        conn,
                        tab,
                        number,
                        edit,
                    };
                    self.dispatch(conn, request);
                }
            }
        }
        let Some(editor) = &mut self.row_editor else {
            return Task::none();
        };
        for old in editor.take_old() {
            self.worker.free(old);
        }
        // Not after every message: the next piece can be on its way already.
        if let Some((i, fill)) = editor.next_fill()
            && (goes_on || Some(fill.id()) != before.as_ref())
        {
            self.keep_filling(FillTarget::RowField(i));
        }
        Task::none()
    }

    /// A save that was sent goes on, and a notification tells how it ended. One that
    /// was not sent yet does not happen.
    pub(super) fn close_row_editor(&mut self) {
        if let Some(editor) = self.row_editor.take() {
            if matches!(editor.status, Status::Saving) {
                self.drop_waiting_edit(editor.save_number);
            }
            self.worker.free(editor);
        }
    }

    pub(super) fn delete_confirmed(&mut self) -> Task<Message> {
        if let Some((tab, key, _)) = &self.confirm_delete
            && self.deleting.is_none()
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
            let number = self.next_number();
            self.deleting = Some(number);
            let request = Request::ApplyEdit {
                conn,
                tab,
                number,
                edit,
            };
            self.dispatch(conn, request);
        }
        Task::none()
    }

    /// Also while the server deletes the row: it may never answer. When it does, a
    /// notification says so. A delete that was not sent yet does not happen.
    pub(super) fn delete_cancelled(&mut self) -> Task<Message> {
        self.confirm_delete = None;
        if let Some(number) = self.deleting.take() {
            self.drop_waiting_edit(number);
        }
        Task::none()
    }

    /// Forgets a change of a row that still waits for a connection.
    fn drop_waiting_edit(&mut self, change: u64) {
        for state in self.conns.values_mut() {
            state.pending.retain(|r| !is_edit(r, change));
        }
    }

    /// Closes the row editor and the question about a delete that belong to a tab.
    pub(super) fn close_row_dialogs(&mut self, tab: TabId) {
        if self.row_editor.as_ref().is_some_and(|e| e.tab == tab) {
            self.close_row_editor();
        }
        if matches!(&self.confirm_delete, Some((of, ..)) if *of == tab) {
            let _ = self.delete_cancelled();
        }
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

    /// What a copy or an export of the rows of a data tab has to say: that they
    /// are not those of the server or of the fields that are in view.
    pub(super) fn rows_from_before(&self, tab: TabId) -> Option<String> {
        let d = self.data_tab(tab)?;
        if self.rows_outdated(tab) {
            let name = self.conn_name(self.tab(tab)?.conn);
            return Some(format!("{}.", loaded_before(&name)));
        }
        d.from_before().map(|f| f.sentence().to_string())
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
            self.show_tab(id);
            if let Some(filter) = filter {
                self.load_with(id, |d| d.filter.set(&filter));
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
                loads: Box::default(),
                order_by: ClauseText::new(""),
                sort: None,
                limit: DEFAULT_DATA_LIMIT.to_string(),
                query: QueryState::default(),
                structure: Load::Idle,
            }),
        );
        self.handle_action(Action::ReloadData(id));
    }

    /// Asks for the rows of a data tab with what is in its fields now. While a
    /// load is running, it waits for that one, and while the worker reads a long
    /// paste for a field, for that.
    pub(super) fn reload_data(&mut self, tab: TabId) {
        if let Some(d) = self.data_mut(tab)
            && (d.filter.is_reading() || d.order_by.is_reading())
        {
            d.filter.load_when_read();
            d.order_by.load_when_read();
            return;
        }
        self.load_with(tab, |_| {});
    }

    /// The same, after the app itself put something else in the fields.
    pub(super) fn load_with(&mut self, tab: TabId, change: impl FnOnce(&mut DataTab)) {
        if self.completion.as_ref().is_some_and(|c| c.at.tab == tab) {
            self.completion = None;
        }
        let Some(d) = self.data_mut(tab) else {
            return;
        };
        let said_before = d.from_before().is_some();
        change(d);
        let asked = d.typed();
        self.free_old_clauses(tab);
        self.load_rows(tab, asked, said_before);
    }

    /// Asks for the same rows again, whatever the user is typing.
    pub(super) fn refresh_rows(&mut self, tab: TabId) {
        if let Some(asked) = self.data_tab(tab).map(|d| d.wanted().clone()) {
            self.load_rows(tab, asked, false);
        }
    }

    /// After a row was changed. Not when that was on a connection that is gone:
    /// it would connect again, maybe to another server. Then the tab says so. And
    /// not when it was not on the `current` one: the rows can be newer. When it is not
    /// `certain` that it was changed, the server can still be busy with it. So the
    /// tab says it then too, until the user asks for the rows again.
    fn refresh_changed(&mut self, tab: TabId, current: bool, certain: bool) {
        let Some(conn) = self.tab(tab).map(|t| t.conn) else {
            return;
        };
        let open = self.conns.get(&conn).is_some_and(ConnState::is_connected);
        if self.rows_outdated(tab) {
            return;
        }
        let loads = self.data_tab(tab).is_some_and(|d| d.query.running);
        let again = open && current && !self.is_leaving();
        if again && (certain || !loads) {
            self.refresh_rows(tab);
        }
        if !again || !certain {
            self.rows_may_be_old(tab);
        }
    }

    /// Also those that are on their way: they were asked for before this.
    pub(super) fn rows_may_be_old(&mut self, tab: TabId) {
        if let Some(d) = self.data_mut(tab) {
            d.loads.changed_since = true;
            d.loads.changed_during = d.query.running;
        }
    }

    /// Forgets the loads that wait, for another one or for a long paste, in the
    /// data tabs on `conn` or in all of them. Later they would connect again by
    /// themselves, maybe to another server than the user saw. Says whether there
    /// were any.
    pub(super) fn forget_loads(&mut self, conn: Option<ConnId>, why: &str) -> bool {
        let tabs = self.tabs.iter_mut();
        let tabs = tabs.filter(|t| conn.is_none_or(|conn| conn == t.conn));
        let tabs: Vec<TabId> = tabs
            .filter_map(|t| match &mut t.kind {
                TabKind::Data(d) => d.forget_load().then_some(t.id),
                _ => None,
            })
            .collect();
        for &tab in &tabs {
            self.log_in(tab, &format!("Nothing was loaded: {why}"));
        }
        !tabs.is_empty()
    }

    /// Does the load that waited for another one.
    pub(super) fn load_again(&mut self, tab: TabId) {
        if self.is_leaving() {
            self.forget_loads(None, ABOUT_TO_CLOSE);
            return;
        }
        if let Some(d) = self.data_mut(tab)
            && let Some(asked) = d.loads.again.take()
        {
            // While it waited the tab said so.
            self.load_rows(tab, asked, true);
        }
    }

    /// Asks for the structure too when that is not there or can be from another
    /// server: rows are changed by the key that it gives. For `said_before` see
    /// [`Loads`].
    fn load_rows(&mut self, tab: TabId, asked: Asked, said_before: bool) {
        let Some(conn) = self.tab(tab).map(|t| t.conn) else {
            return;
        };
        let mode = self.mode(conn);
        let settings = self.settings_number(conn);
        let Some(d) = self.data_mut(tab) else {
            return;
        };
        if d.query.running {
            d.loads.again = Some(asked);
            return;
        }
        d.loads.again = None;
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
        d.loads.said_before = said_before;
        d.loads.asked = asked.clone();
        d.loads.changed_during = false;
        let doing = d.next_load();
        d.query.start();
        d.query.doing = doing;
        let rows = Request::SelectTable {
            conn,
            tab,
            database,
            table,
            filter: asked.filter,
            order_by: asked.order_by,
            limit: asked.limit,
            mode,
        };
        for request in structure.into_iter().chain([rows]) {
            self.dispatch(conn, request);
        }
    }

    pub(super) fn data_mut(&mut self, tab: TabId) -> Option<&mut DataTab> {
        match &mut self.tab_mut(tab)?.kind {
            TabKind::Data(d) => Some(d),
            _ => None,
        }
    }

    pub fn data_tab(&self, tab: TabId) -> Option<&DataTab> {
        match &self.tab(tab)?.kind {
            TabKind::Data(d) => Some(d),
            _ => None,
        }
    }

    pub(super) fn open_row_editor(&mut self, tab: TabId, mode: Mode) {
        if !self.can_change_rows(tab) {
            return;
        }
        let number = self.next_number();
        let Some(t) = self.tab(tab) else { return };
        let conn = t.conn;
        let TabKind::Data(d) = &t.kind else { return };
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
        .with_caution(self.mode(conn).confirms_writes())
        .with_number(number);
        if let Some(key) = editor.fetch_key() {
            let req = Request::FetchRow {
                conn,
                number,
                database: d.database.clone(),
                table: d.table.clone(),
                key: key.clone(),
            };
            self.dispatch(conn, req);
        }
        self.close_row_editor();
        self.row_editor = Some(editor);
        self.row_editor_opened = Some(self.motion.now);
        self.menu = None;
        self.animate(400);
    }

    /// The table and the connection of a change of a row. Its tab can be closed
    /// by the time of the answer, or another one in front.
    pub(super) fn edit_label(&self, conn: ConnId, edit: &RowEdit) -> String {
        let (database, table) = edit.table();
        self.label(&format!("{database}.{table}"), conn)
    }

    /// Tells about a change of a row, and what waits for it. By now that can be
    /// closed, or another one can be open. `label` is as it was called when it was
    /// sent: that can be another server by now. And the connection of the tab is
    /// maybe not the `current` one that it was on.
    pub(super) fn edit_done(
        &mut self,
        label: &str,
        tab: TabId,
        number: u64,
        edit: &RowEdit,
        result: Result<u64, EditError>,
        current: bool,
    ) {
        let now = self.motion.now;
        let changed = !matches!(result, Err(EditError::Failed(_)));
        let certain = result.is_ok();
        let was_delete = self.deleting == Some(number);
        let saving =
            |e: &&mut RowEditor| e.save_number == number && matches!(e.status, Status::Saving);
        let was_save = self.row_editor.as_mut().filter(saving).is_some();
        if was_delete {
            self.confirm_delete = None;
            self.deleting = None;
        }
        if !was_delete && !was_save {
            self.late_edit(label, edit, result);
        } else {
            match result {
                Ok(_) => {
                    let summary = edit.describe();
                    if was_save {
                        self.close_row_editor();
                    }
                    self.log(format!("[{label}] {summary}"));
                    self.toast(ToastKind::Success, "Saved", format!("{label}: {summary}"));
                }
                Err(error) => {
                    let (what, e) = match (error, was_delete) {
                        (EditError::Failed(e), true) => ("Delete failed", e),
                        (EditError::Failed(e), false) => ("Saving failed", e),
                        (EditError::Unknown(e), deletes) => maybe_edited(deletes, &e),
                    };
                    self.log(format!("[{label}] {what}: {e}"));
                    match self.row_editor.as_mut().filter(saving) {
                        Some(editor) => editor.save_failed(e, now),
                        None => self.toast(ToastKind::Error, what, format!("{label}: {e}")),
                    }
                }
            }
        }
        if changed {
            self.refresh_changed(tab, current, certain);
        }
        self.animate(900);
    }

    /// The newest values of a row, for the row editor.
    pub(super) fn row_fetched(&mut self, number: u64, result: Result<Vec<Cell>, String>) {
        let now = self.motion.now;
        // By now the dialog can be closed, or another one can be open.
        match &mut self.row_editor {
            Some(editor) if editor.number == number && matches!(editor.status, Status::Loading) => {
                editor.loaded(result, now);
                self.animate(900);
            }
            _ => self.worker.free(result),
        }
    }

    pub(super) fn edit_answered(
        &mut self,
        conn: ConnId,
        tab: TabId,
        number: u64,
        edit: &RowEdit,
        result: Result<u64, EditError>,
    ) {
        let label = self.edit_label(conn, edit);
        self.edit_done(&label, tab, number, edit, result, true);
    }
}
