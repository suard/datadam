//! The result grid: selecting cells, copying, sorting and scrolling.

use iced::widget::operation::{AbsoluteOffset, RelativeOffset};
use iced::widget::scrollable;

use super::*;
use crate::ui::format::{count, plural, thousands};
use crate::ui::log::numbered;
use crate::ui::log_selection::Selection;
use crate::worker::TextOf;
use datadam_core::domain::Sort;

/// Scroll position of a result grid, so only the visible rows get drawn.
#[derive(Clone, Copy, Debug, Default)]
pub struct GridScroll {
    pub x: f32,
    pub y: f32,
    pub height: f32,
    pub width: f32,
}

/// A block of selected cells: from where it started to where it ends now,
/// as (row, column) of the shown (possibly sorted) result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GridSelection {
    pub anchor: (usize, usize),
    pub focus: (usize, usize),
    /// The mouse button is still down: entering a cell moves the focus.
    pub dragging: bool,
}

impl GridSelection {
    pub fn block(&self) -> Block {
        Block::spanning(self.anchor, self.focus)
    }
}

/// Next step when a column header is clicked: ascending → descending → off.
fn next_sort(current: Option<Sort>, column: usize) -> Option<Sort> {
    match current {
        Some(s) if s.column == column && !s.descending => Some(Sort {
            column,
            descending: true,
        }),
        Some(s) if s.column == column => None,
        _ => Some(Sort {
            column,
            descending: false,
        }),
    }
}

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
        if self.log_view.selection.is_some() {
            self.log_view.selection = Some(Selection::all(numbered(self)));
            return Task::none();
        }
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
        if let Some(text) = self.selected_in_log() {
            return self.copy(text, "Log");
        }
        match self.active_tab {
            Some(tab) => self.copy_block(tab),
            None => Task::none(),
        }
    }

    pub(super) fn copy_block(&mut self, tab: TabId) -> Task<Message> {
        let Some(block) = self.selection_block(tab) else {
            return Task::none();
        };
        let Some((conn, rs)) = self
            .tab(tab)
            .and_then(|t| Some((t.conn, t.kind.query()?.selected_result()?)))
        else {
            return Task::none();
        };
        let label = format!("{} as TSV", block.size_label());
        let what = TextOf::Block {
            result: rs.clone(),
            block,
            format: export::Format::Tsv,
            options: export::Options {
                header: false,
                null: "",
                table: String::new(),
                dialect: self.dialect(conn),
            },
            line_break: true,
        };
        self.copy_text_of(what, label, None)
    }

    pub(super) fn copy_cell(&mut self, tab: TabId, row: usize, col: usize) -> Task<Message> {
        let Some(cell) = self.shown_rows(tab).and_then(|rows| rows.cell(row, col)) else {
            return Task::none();
        };
        let what = TextOf::Cell(cell.clone());
        self.copy_text_of(what, "Cell value".into(), None)
    }

    pub(super) fn copy_row(&mut self, tab: TabId, row: usize) -> Task<Message> {
        let Some(rows) = self.shown_rows(tab).filter(|rows| row < rows.len()) else {
            return Task::none();
        };
        let what = TextOf::Row {
            rows: rows.clone(),
            row,
        };
        self.copy_text_of(what, "Row as TSV".into(), None)
    }

    /// The rows of the result that a tab shows.
    pub fn shown_rows(&self, tab: TabId) -> Option<&Rows> {
        Some(&self.tab(tab)?.kind.query()?.selected_result()?.rows)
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
        let rows = rs.rows.len() as u64;
        let label = match part {
            Some(why) => format!(
                "Only the {} loaded {} as TSV, with header. {why}",
                thousands(rows),
                plural(rows, "row")
            ),
            None => format!("{} as TSV, with header", count(rows, "row")),
        };
        let what = TextOf::Block {
            block: Block::all(rs),
            result: rs.clone(),
            format: export::Format::Tsv,
            options,
            line_break: false,
        };
        let label = match self.rows_from_before(tab) {
            Some(why) => format!("{label}. {why}"),
            None => label,
        };
        self.copy_text_of(what, label, Some(CopyTarget::Result(tab)))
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
                if q.running || q.results.is_empty() {
                    return Task::none();
                }
                q.sort = next_sort(q.sort, column);
                if q.sort.is_none() {
                    q.clear_sort();
                    self.reordered(tab);
                } else {
                    self.sort_next(tab);
                }
            }
            TabKind::Structure(_) | TabKind::Relations(_) => {}
        }
        Task::none()
    }

    /// Asks the worker for the order that the header shows, one at a time.
    fn sort_next(&mut self, tab: TabId) {
        let now = self.motion.now;
        let Some(q) = self.tab_mut(tab).and_then(|t| t.kind.query_mut()) else {
            return;
        };
        let Some((rows, sort)) = q.next_job() else {
            return;
        };
        q.sort_out = Some(now);
        let generation = q.generation;
        self.send(Request::Sort {
            tab,
            generation,
            rows,
            sort,
        });
    }

    /// The worker is done with a sort. By now the tab can show other rows, or
    /// want another order.
    pub(super) fn sorted(
        &mut self,
        tab: TabId,
        generation: u64,
        sort: Sort,
        rows: Result<Rows, String>,
    ) {
        let Some(q) = self.tab_mut(tab).and_then(|t| t.kind.query_mut()) else {
            return;
        };
        q.sort_out = None;
        let wanted = q.generation == generation && q.sort == Some(sort);
        match rows {
            Ok(rows) if wanted => {
                q.apply_sort(sort, rows);
                self.reordered(tab);
            }
            Ok(_) => {}
            Err(e) => {
                if wanted {
                    // The header says how the rows are, and it is not tried
                    // again and again.
                    q.sort = q.applied;
                }
                self.log(format!("Sorting failed: {e}"));
                if wanted {
                    self.toast(ToastKind::Error, "Sorting failed", e);
                }
            }
        }
        self.sort_next(tab);
    }

    /// The rows of a tab are in another order: it shows the first ones, and a
    /// menu for one of them would now be for another.
    fn reordered(&mut self, tab: TabId) {
        if let Some(q) = self.tab_mut(tab).and_then(|t| t.kind.query_mut()) {
            q.scroll.y = 0.0;
        }
        let of_tab = |menu: &Menu| matches!(menu, Menu::Cell { tab: of, .. } if *of == tab);
        self.menu.take_if(|open| of_tab(&open.menu));
        self.tasks.push(scroll_grid_to_top(tab));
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    pub(super) fn selection_block_any_direction() {
        let sel = GridSelection {
            anchor: (5, 3),
            focus: (1, 1),
            dragging: false,
        };
        assert_eq!(
            sel.block(),
            Block {
                rows: 1..6,
                cols: 1..4
            }
        );
    }

    #[test]
    pub(super) fn header_click_cycles_ascending_descending_off() {
        let asc = Some(Sort {
            column: 1,
            descending: false,
        });
        let desc = Some(Sort {
            column: 1,
            descending: true,
        });
        assert_eq!(next_sort(None, 1), asc);
        assert_eq!(next_sort(asc, 1), desc);
        assert_eq!(next_sort(desc, 1), None);
        // Another column starts over at ascending.
        assert_eq!(
            next_sort(desc, 2),
            Some(Sort {
                column: 2,
                descending: false
            })
        );
    }
}
