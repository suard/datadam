//! Foreign keys: which result columns link to another row, and the peek window
//! that shows it.

use super::grid::TakeAt;
use super::result::{ShownColumns, ShownFor};
use super::*;
use crate::ui::fk_peek::{PeekLinks, PeekState};
use crate::ui::results::Columns;
use datadam_core::domain::fk::ColumnLink;

impl App {
    pub(super) fn peek_cell(&mut self, tab: TabId, row: usize, col: usize) -> Task<Message> {
        let Some((link, key)) = self.cell_key(tab, row, col) else {
            return Task::none();
        };
        let Some(conn) = self.tab(tab).map(|t| t.conn) else {
            return Task::none();
        };
        let fk = link.fk;
        let (peek, id) = FkPeek::open(
            conn,
            self.pointer.position(),
            fk.ref_database.clone(),
            fk.ref_table.clone(),
            key.clone(),
        );
        self.fk_peek = Some(peek);
        self.peek_opened = Some(self.motion.now);
        self.animate(300);
        self.fetch_referenced(conn, id, fk.ref_database, fk.ref_table, key);
        Task::none()
    }

    pub(super) fn peek_follow(&mut self, col: usize) -> Task<Message> {
        let Some(peek) = &self.fk_peek else {
            return Task::none();
        };
        let conn = peek.conn;
        let PeekState::Ready { columns, cells } = &peek.current().state else {
            return Task::none();
        };
        let Some(link) = self.links_for(conn, columns).swap_remove_opt(col) else {
            return Task::none();
        };
        let Some(key) = link.key(cells) else {
            return Task::none();
        };
        let fk = link.fk;
        let id = self.fk_peek.as_mut().expect("checked above").follow(
            fk.ref_database.clone(),
            fk.ref_table.clone(),
            key.clone(),
        );
        self.fetch_referenced(conn, id, fk.ref_database, fk.ref_table, key);
        Task::none()
    }

    pub(super) fn peek_back(&mut self) -> Task<Message> {
        if let Some(peek) = &mut self.fk_peek {
            peek.back();
        }
        Task::none()
    }

    pub(super) fn peek_close(&mut self) -> Task<Message> {
        self.fk_peek = None;
        Task::none()
    }

    pub(super) fn peek_open_table(&mut self) -> Task<Message> {
        if let Some(peek) = self.fk_peek.take() {
            let e = peek.current();
            let filter = self.dialect(peek.conn).key_filter(&e.key);
            self.open_data(peek.conn, e.database.clone(), e.table.clone(), Some(filter));
        }
        Task::none()
    }

    /// The foreign key of a result cell and the key of the row it refers to.
    pub fn cell_key(&self, tab: TabId, row: usize, col: usize) -> Option<(ColumnLink, RowKey)> {
        let cells = self
            .tab(tab)?
            .kind
            .query()?
            .selected_result()?
            .rows
            .row(row)?;
        let link = self.links(tab).get(col)?.clone()?;
        let key = link.key(cells)?;
        Some((link, key))
    }

    pub(super) fn fetch_referenced(
        &mut self,
        conn: ConnId,
        peek: u64,
        database: String,
        table: String,
        key: RowKey,
    ) {
        // So the keys in the fetched row can be followed too.
        self.load_fks(conn, [database.clone()]);
        self.dispatch(
            conn,
            Request::FetchReferenced {
                conn,
                peek,
                database,
                table,
                key,
            },
        );
    }

    /// Loads the foreign keys of every database a tab's result comes from.
    pub(super) fn load_fks_for_tab(&mut self, tab: TabId) {
        let Some(t) = self.tab(tab) else { return };
        let conn = t.conn;
        let databases = t.kind.query().map(|q| q.databases.clone());
        let databases = databases.unwrap_or_default();
        self.load_fks(conn, databases);
    }

    /// Asks for the foreign keys of databases not known (or asked for) yet.
    pub(super) fn load_fks(&mut self, conn: ConnId, databases: impl IntoIterator<Item = String>) {
        let state = self.conns.entry(conn).or_default();
        let round = state.round;
        for database in state.fks.request(databases) {
            self.dispatch(
                conn,
                Request::ForeignKeys {
                    conn,
                    round,
                    database,
                },
            );
        }
    }

    /// Foreign key link of each column of a tab's shown result.
    pub fn links(&self, tab: TabId) -> &[Option<ColumnLink>] {
        let query = self.tab(tab).and_then(|t| t.kind.query());
        query.map_or(&[], QueryState::links)
    }

    /// Works out again what the grid in view needs to know of its columns, when
    /// that changed. A tab that is not in view waits until it is.
    pub(super) fn keep_columns(&mut self) {
        let font = self.grid_font();
        let Some(tab) = self.active_tab.and_then(|id| self.tab(id)) else {
            return;
        };
        let Some(query) = tab.kind.query() else {
            return;
        };
        let state = self.conns.get(&tab.conn);
        let of = ShownFor {
            generation: query.generation,
            result: query.selected_index(),
            font,
            keys: state.map(|s| (s.round, s.fks.changes())),
        };
        if query.shown_columns.of == Some(of) {
            return;
        }
        let shown = match query.selected_result() {
            Some(rs) => ShownColumns {
                of: Some(of),
                places: Columns::new(rs, font),
                links: self.links_for(tab.conn, &rs.columns),
            },
            None => ShownColumns {
                of: Some(of),
                ..ShownColumns::default()
            },
        };
        if let Some(query) = self.active_query_mut() {
            query.shown_columns = shown;
        }
    }

    /// The same for the row in the window next to the mouse.
    pub(super) fn keep_peek_links(&mut self) {
        let Some(peek) = &self.fk_peek else { return };
        let state = self.conns.get(&peek.conn);
        let of = state.map(|s| (s.round, s.fks.changes()));
        let entry = peek.current();
        let PeekState::Ready { columns, .. } = &entry.state else {
            return;
        };
        if entry.links.of == of && entry.links.links.len() == columns.len() {
            return;
        }
        let links = self.links_for(peek.conn, columns);
        if let Some(peek) = &mut self.fk_peek {
            peek.current_mut().links = PeekLinks { of, links };
        }
    }

    pub(super) fn peek_scrolled(&mut self, y: f32) -> Task<Message> {
        if let Some(peek) = &mut self.fk_peek {
            peek.scrolled = y;
        }
        Task::none()
    }

    /// Foreign key link of each of `columns` (of a result on `conn`).
    pub fn links_for(&self, conn: ConnId, columns: &[ColumnMeta]) -> Vec<Option<ColumnLink>> {
        let Some(state) = self.conns.get(&conn) else {
            return vec![None; columns.len()];
        };
        state.fks.links(columns)
    }
}
