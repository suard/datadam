//! The Structure tab: columns, indexes, DDL and the exact row count.

use super::*;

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
        if !action.is_edit()
            && let Some(s) = self.structure_mut(tab)
            && (s.ddl_fill.is_none() || matches!(action, text_editor::Action::Scroll { .. }))
        {
            s.ddl.perform(action);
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
}
