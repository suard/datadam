//! The Structure tab: columns, indexes, DDL and the exact row count.

use super::*;
use crate::ui::column_list::ColumnList;
use crate::ui::fill::Then;
use datadam_core::domain::TableStructure;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StructureView {
    Columns,
    Indexes,
    Ddl,
    Info,
}

/// The exact row count of a Structure tab's table.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum CountState {
    #[default]
    Idle,
    Counting,
    /// `at` is the local time of the count, `HH:MM`.
    Done {
        rows: u64,
        at: String,
    },
    Failed(String),
}

pub struct StructureTab {
    pub database: String,
    pub table: String,
    pub structure: Load<TableStructure>,
    /// Where each column of the structure is in the list of them.
    pub(crate) columns: ColumnList,
    /// How far that list is scrolled.
    pub(crate) scrolled: f32,
    pub props: Load<TableProps>,
    pub count: CountState,
    pub view: StructureView,
    /// Read-only editor that shows the DDL (selectable, with highlighting).
    pub ddl: Editor,
    /// When the structure arrived (fade-in).
    pub loaded: Option<Instant>,
}

impl StructureTab {
    /// For a tab that asks for the structure and the properties right away.
    pub(super) fn new(database: String, table: String) -> Self {
        Self {
            database,
            table,
            structure: Load::Loading,
            columns: ColumnList::default(),
            scrolled: 0.0,
            props: Load::Loading,
            count: CountState::Idle,
            view: StructureView::Columns,
            ddl: Editor::default(),
            loaded: None,
        }
    }

    /// Something is still on its way: the structure, the properties or the
    /// exact count (so the tab shows a spinner and animations keep running).
    pub fn is_loading(&self) -> bool {
        matches!(self.structure, Load::Idle | Load::Loading)
            || matches!(self.props, Load::Loading)
            || self.count == CountState::Counting
    }
}

impl App {
    pub(super) fn structure_mut(&mut self, tab: TabId) -> Option<&mut StructureTab> {
        match &mut self.tab_mut(tab)?.kind {
            TabKind::Structure(s) => Some(s),
            _ => None,
        }
    }

    pub(super) fn count_rows(&mut self, tab: TabId) -> Task<Message> {
        let Some(t) = self.tab_mut(tab) else {
            return Task::none();
        };
        let conn = t.conn;
        let TabKind::Structure(s) = &mut t.kind else {
            return Task::none();
        };
        if s.count == CountState::Counting {
            return Task::none();
        }
        s.count = CountState::Counting;
        let request = Request::CountRows {
            conn,
            tab,
            database: s.database.clone(),
            table: s.table.clone(),
        };
        self.dispatch(conn, request);
        self.animate(600);
        Task::none()
    }

    pub(super) fn copy_ddl(&mut self, tab: TabId) -> Task<Message> {
        let ddl = match self.tab(tab).map(|t| &t.kind) {
            Some(TabKind::Structure(StructureTab {
                structure: Load::Ready(s),
                ..
            })) => s.ddl.clone(),
            _ => return Task::none(),
        };
        self.copied = Some((CopyTarget::Ddl(tab), self.motion.now));
        self.animate(1500);
        self.copy(ddl, "DDL")
    }

    pub(super) fn ddl_action(&mut self, tab: TabId, action: text_editor::Action) -> Task<Message> {
        // Read-only: allow selecting and copying, but no edits.
        if let Some(s) = self.structure_mut(tab) {
            s.ddl.look(action);
        }
        Task::none()
    }

    pub(super) fn structure_scrolled(&mut self, tab: TabId, y: f32) -> Task<Message> {
        if let Some(s) = self.structure_mut(tab) {
            s.scrolled = y;
        }
        Task::none()
    }

    pub(super) fn set_structure_view(&mut self, tab: TabId, view: StructureView) -> Task<Message> {
        let now = self.motion.now;
        if let Some(s) = self.structure_mut(tab) {
            s.view = view;
            s.loaded = Some(now);
        }
        self.animate(300);
        Task::none()
    }

    pub(super) fn props_loaded(&mut self, tab: TabId, result: Result<Box<TableProps>, String>) {
        if let Some(s) = self.structure_mut(tab) {
            s.props = result.map(|p| *p).into();
        }
    }

    pub(super) fn rows_counted(&mut self, tab: TabId, result: Result<u64, String>) {
        if let Some(s) = self.structure_mut(tab) {
            s.count = match result {
                Ok(rows) => CountState::Done {
                    rows,
                    at: jiff::ZonedDateTime::now().strftime("%H:%M").to_string(),
                },
                Err(e) => CountState::Failed(e),
            };
        }
        self.animate(600);
    }

    /// Also for a data tab: its rows are changed by the key that this gives.
    pub(super) fn structure_loaded(&mut self, tab: TabId, result: Result<TableStructure, String>) {
        let now = self.motion.now;
        let active = self.active_tab == Some(tab);
        let label = self.tab(tab).map(|t| self.tab_label(t));
        let mut failed = None;
        if let Some(t) = self.tab_mut(tab) {
            match &mut t.kind {
                TabKind::Data(d) => {
                    d.structure = result.into();
                    return;
                }
                TabKind::Structure(s) => {
                    t.unseen = !active;
                    s.loaded = Some(now);
                    match &result {
                        Ok(v) => {
                            s.ddl.start_over(v.ddl.clone().into(), Then::Start);
                            s.columns = ColumnList::new(&v.columns);
                        }
                        Err(e) => failed = Some(e.clone()),
                    }
                    s.structure = result.into();
                }
                _ => {}
            }
        }
        self.keep_filling(FillTarget::Ddl(tab));
        if let (Some(label), Some(e)) = (label, failed) {
            self.toast(ToastKind::Error, format!("Loading {label} failed"), e);
        }
        self.animate(600);
    }
}
