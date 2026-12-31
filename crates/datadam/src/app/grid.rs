//! The result grid: selecting cells, copying, sorting and scrolling.

use super::exporting::Export;
use super::*;
use crate::ui::format::{count, plural, thousands};

pub fn grid_header_id(tab: TabId) -> Id {
    Id::from(format!("grid-header-{tab}"))
}

pub fn grid_body_id(tab: TabId) -> Id {
    Id::from(format!("grid-body-{tab}"))
}

pub(super) fn reset_grid_scroll(tab: TabId) -> Task<Message> {
    Task::batch([
        operation::snap_to(grid_body_id(tab), RelativeOffset::START),
        operation::snap_to(grid_header_id(tab), RelativeOffset::START),
    ])
}

/// Goes to the first row, at the same columns.
pub(super) fn scroll_grid_to_top(tab: TabId) -> Task<Message> {
    let top = AbsoluteOffset {
        x: None,
        y: Some(0.0),
    };
    operation::scroll_to(grid_body_id(tab), top)
}

/// Takes element `i` out of a vector of options.
pub(super) trait TakeAt<T> {
    fn swap_remove_opt(self, i: usize) -> Option<T>;
}

impl<T> TakeAt<T> for Vec<Option<T>> {
    fn swap_remove_opt(mut self, i: usize) -> Option<T> {
        if i < self.len() {
            self.swap_remove(i)
        } else {
            None
        }
    }
}

impl App {
    /// Puts the grid where it was in the tab in view. A tab takes over the
    /// widgets of the one before it, and those are where that one was.
    pub(super) fn restore_grid_scroll(&self) -> Task<Message> {
        let tab = self.active_tab.and_then(|id| self.tab(id));
        let Some((id, query)) = tab.and_then(|t| Some((t.id, t.kind.query()?))) else {
            return Task::none();
        };
        let x = Some(query.scroll.x);
        let y = Some(query.scroll.y);
        Task::batch([
            operation::scroll_to(grid_body_id(id), AbsoluteOffset { x, y }),
            operation::scroll_to(grid_header_id(id), AbsoluteOffset { x, y: None }),
        ])
    }

    pub(super) fn cell_press(&mut self, tab: TabId, row: usize, col: usize) -> Task<Message> {
        if self.modifiers.command() && self.cell_key(tab, row, col).is_some() {
            return self.update(Message::PeekCell { tab, row, col });
        }
        self.fk_peek = None;
        let extend = self.modifiers.shift();
        if let Some(q) = self.tab_mut(tab).and_then(|t| t.kind.query_mut()) {
            let anchor = match q.selection {
                Some(sel) if extend => sel.anchor,
                _ => (row, col),
            };
            q.selection = Some(GridSelection {
                anchor,
                focus: (row, col),
                dragging: true,
            });
        }
        Task::none()
    }

    pub(super) fn cell_enter(&mut self, tab: TabId, row: usize, col: usize) -> Task<Message> {
        if let Some(q) = self.tab_mut(tab).and_then(|t| t.kind.query_mut())
            && let Some(sel) = &mut q.selection
            && sel.dragging
        {
            sel.focus = (row, col);
        }
        Task::none()
    }

    pub(super) fn mouse_released(&mut self) -> Task<Message> {
        for t in &mut self.tabs {
            if let Some(sel) = t.kind.query_mut().and_then(|q| q.selection.as_mut()) {
                sel.dragging = false;
            }
        }
        Task::none()
    }

    pub(super) fn row_press(&mut self, tab: TabId, row: usize) -> Task<Message> {
        let extend = self.modifiers.shift();
        if let Some(q) = self.tab_mut(tab).and_then(|t| t.kind.query_mut()) {
            let last_col = q
                .selected_result()
                .map_or(0, |rs| rs.columns.len().saturating_sub(1));
            let first_row = match q.selection {
                Some(sel) if extend => sel.anchor.0,
                _ => row,
            };
            q.selection = Some(GridSelection {
                anchor: (first_row, 0),
                focus: (row, last_col),
                dragging: false,
            });
        }
        Task::none()
    }

    pub(super) fn select_all(&mut self) -> Task<Message> {
        if let Some(q) = self.active_query_mut()
            && let Some(rs) = q.selected_result()
            && !rs.rows.is_empty()
            && !rs.columns.is_empty()
        {
            let end = (rs.rows.len() - 1, rs.columns.len() - 1);
            q.selection = Some(GridSelection {
                anchor: (0, 0),
                focus: end,
                dragging: false,
            });
        }
        Task::none()
    }

    pub(super) fn copy_selection(&mut self) -> Task<Message> {
        let Some(tab) = self.active_tab else {
            return Task::none();
        };
        let Some(block) = self.selection_block(tab) else {
            return Task::none();
        };
        let Some((conn, rs)) = self
            .tab(tab)
            .and_then(|t| Some((t.conn, t.kind.query()?.selected_result()?)))
        else {
            return Task::none();
        };
        let export = Export {
            rs: rs.clone(),
            format: export::Format::Tsv,
            options: export::Options {
                header: false,
                null: "",
                table: String::new(),
                dialect: self.dialect(conn),
            },
            block,
        };
        let what = format!("{} as TSV", export.block.size_label());
        self.copy_export(export, true, what, None)
    }

    pub(super) fn copy_result(&mut self, tab: TabId) -> Task<Message> {
        if !self.busy_with_rows(tab) && self.ask_before_large_copy(tab, false) {
            return Task::none();
        }
        self.copy_all_rows(tab)
    }

    /// [`Self::copy_result`], without a question.
    pub(super) fn copy_all_rows(&mut self, tab: TabId) -> Task<Message> {
        let Some((conn, q, rs)) = self
            .tab(tab)
            .and_then(|t| Some((t.conn, t.kind.query()?)))
            // With an error in view, the rows that are kept are older.
            .filter(|(_, q)| q.error.is_none())
            .and_then(|(conn, q)| Some((conn, q, q.selected_result()?)))
        else {
            return Task::none();
        };
        if !q.shows_rows() || self.busy_with_rows(tab) {
            self.say_busy(tab);
            return Task::none();
        }
        let options = export::Options {
            header: true,
            null: "NULL",
            table: String::new(),
            dialect: self.dialect(conn),
        };
        let part = self.only_loaded(tab);
        let query = self.tab(tab).and_then(|t| t.kind.query());
        if part.is_none() && query.is_some_and(|q| q.unread().is_some()) {
            // Not all rows are loaded: the query runs again for them.
            return self.start_whole_export(tab, None, export::Format::Tsv, options, false);
        }
        let export = Export {
            block: Block::all(rs),
            rs: rs.clone(),
            format: export::Format::Tsv,
            options,
        };
        let rows = export.rs.rows.len() as u64;
        let what = match part {
            Some(why) => format!(
                "Only the {} loaded {} as TSV, with header. {why}",
                thousands(rows),
                plural(rows, "row")
            ),
            None => format!("{} as TSV, with header", count(rows, "row")),
        };
        let what = match self.rows_from_before(tab) {
            Some(why) => format!("{what}. {why}"),
            None => what,
        };
        self.copy_export(export, false, what, Some(CopyTarget::Result(tab)))
    }

    pub(super) fn select_result(&mut self, tab: TabId, i: usize) -> Task<Message> {
        let now = self.motion.now;
        if let Some(q) = self.tab_mut(tab).and_then(|t| t.kind.query_mut()) {
            q.show_result(i);
            q.scroll = GridScroll::default();
            q.finished = Some(now);
        }
        self.animate(1200);
        reset_grid_scroll(tab)
    }

    pub(super) fn sort_column(&mut self, tab: TabId, column: usize) -> Task<Message> {
        let Some(dialect) = self.tab(tab).map(|t| self.dialect(t.conn)) else {
            return Task::none();
        };
        let Some(t) = self.tab_mut(tab) else {
            return Task::none();
        };
        match &mut t.kind {
            TabKind::Data(d) => {
                let Some(name) = d
                    .query
                    .selected_result()
                    .and_then(|rs| rs.columns.get(column))
                    .map(|c| c.name.clone())
                else {
                    return Task::none();
                };
                // Sort on the server, so it also holds beyond the row limit.
                let current = d.sort.as_ref().map(|(n, desc)| Sort {
                    column: if *n == name { column } else { usize::MAX },
                    descending: *desc,
                });
                let sort = next_sort(current, column);
                self.load_with(tab, |d| match sort {
                    Some(s) => {
                        d.order_by.set(&format!(
                            "{} {}",
                            dialect.quote_ident(&name),
                            if s.descending { "DESC" } else { "ASC" }
                        ));
                        d.sort = Some((name, s.descending));
                    }
                    None => {
                        d.order_by.set("");
                        d.sort = None;
                    }
                });
            }
            TabKind::Sql(s) => {
                let q = &mut s.query;
                if q.running {
                    return Task::none();
                }
                let sort = next_sort(q.sort, column);
                q.sort_by(sort);
                q.scroll.y = 0.0;
                return scroll_grid_to_top(tab);
            }
            TabKind::Structure(_) | TabKind::Relations(_) => {}
        }
        Task::none()
    }

    pub(super) fn grid_header_scrolled(&mut self, tab: TabId, x: f32) -> Task<Message> {
        // Scrolled with the mouse over the header: the body follows.
        match self.tab_mut(tab).and_then(|t| t.kind.query_mut()) {
            Some(q) if q.scroll.x != x => {
                q.scroll.x = x;
                operation::scroll_to(
                    grid_body_id(tab),
                    AbsoluteOffset {
                        x: Some(x),
                        y: None,
                    },
                )
            }
            _ => Task::none(),
        }
    }

    pub(super) fn grid_scrolled(
        &mut self,
        tab: TabId,
        viewport: scrollable::Viewport,
    ) -> Task<Message> {
        let offset = viewport.absolute_offset();
        let mut sync = Task::none();
        if let Some(q) = self.tab_mut(tab).and_then(|t| t.kind.query_mut()) {
            if q.scroll.x != offset.x {
                // Keep the header row aligned with the body.
                sync = operation::scroll_to(
                    grid_header_id(tab),
                    AbsoluteOffset {
                        x: Some(offset.x),
                        y: None,
                    },
                );
            }
            q.scroll = GridScroll {
                x: offset.x,
                y: offset.y,
                height: viewport.bounds().height,
                width: viewport.bounds().width,
            };
        }
        sync
    }

    /// The selected cells of a tab's shown result, if any.
    pub fn selection_block(&self, tab: TabId) -> Option<Block> {
        let q = self.tab(tab)?.kind.query()?;
        let block = q.selection?.block().clamp(q.selected_result()?);
        (!block.is_empty()).then_some(block)
    }

    pub(super) fn active_query_mut(&mut self) -> Option<&mut QueryState> {
        let id = self.active_tab?;
        self.tab_mut(id)?.kind.query_mut()
    }

    pub fn cell_texts(&self, tab: TabId, row: usize, col: usize) -> Option<(String, String)> {
        let rs = self.tab(tab)?.kind.query()?.selected_result()?;
        let cells = rs.rows.get(row)?;
        Some((cells.get(col)?.to_clipboard(), row_to_tsv(cells)))
    }
}
