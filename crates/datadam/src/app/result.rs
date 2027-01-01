//! A result: the rows that a tab shows, from which query they are, and the run
//! that goes on for them.

use std::sync::atomic::{AtomicU64, Ordering};

use iced::Font;

use super::*;
use crate::ui::results::{Columns, ROW_HEIGHT};
use datadam_core::domain::Sort;
use datadam_core::domain::fk::ColumnLink;
use datadam_core::usecase::paging::Ran;

/// What a run is for. All but the first two keep the rows on the screen.
#[derive(Debug, Default, Clone)]
pub enum Doing {
    #[default]
    Run,
    /// The rows of a table that shows none yet.
    Load,
    /// Its first rows are there already.
    Rest,
    /// The same query again, for more rows.
    More,
    /// The rows of a table again. `same` when nothing about them was changed,
    /// such as the order or the filter.
    Reload { same: bool },
    /// The same query again, for a file or the clipboard. Counts its rows.
    Export(Exporting),
}

/// How far an export of all rows is, as the screen says it. The rows come in
/// bursts, much faster than anyone can read. So this looks at them once in a
/// while, and counts evenly to what it saw until it looks again.
#[derive(Debug, Default, Clone)]
pub struct Exporting {
    written: Arc<AtomicU64>,
    /// How many times it looked.
    looks: u32,
    /// What it saw the last two times.
    from: u64,
    to: u64,
    /// The number of rows to show.
    pub rows: u64,
}

impl Exporting {
    /// How long it waits before it looks again.
    const LOOK: Duration = Duration::from_millis(500);

    pub(super) fn new(written: Arc<AtomicU64>) -> Self {
        Self {
            written,
            ..Self::default()
        }
    }

    /// Without `glide` the rows go at once to what it saw.
    fn tick(&mut self, elapsed: Duration, glide: bool) {
        let looks = elapsed.as_secs_f64() / Self::LOOK.as_secs_f64();
        if looks as u32 != self.looks {
            self.looks = looks as u32;
            self.from = self.to;
            self.to = self.written.load(Ordering::Relaxed);
        }
        let part = if glide { looks.fract() } else { 1.0 };
        let more = self.to.saturating_sub(self.from) as f64 * part;
        self.rows = self.from + more as u64;
    }
}

/// How long the rows of a table load before the tab shows that. Most are there
/// sooner, and then that would only flicker.
const QUIET_LOAD: Duration = Duration::from_millis(250);

#[derive(Default)]
pub struct QueryState {
    pub running: bool,
    pub started: Option<Instant>,
    /// Where the run puts its first rows.
    pub(super) first: Option<Arc<FirstRows>>,
    /// What the run that is going on does for the results.
    pub doing: Doing,
    /// What the results are from, to ask for more of them.
    pub(super) ran: Option<Ran>,
    /// Shared with the exports that are still running.
    pub results: Vec<Arc<ResultSet>>,
    /// The databases that their columns come from.
    pub(super) databases: Vec<String>,
    pub selected: usize,
    pub error: Option<Failure>,
    pub scroll: GridScroll,
    /// When the last run finished (flash, count-up, fade-in, shake).
    pub finished: Option<Instant>,
    /// Client-side sort of the selected result (SQL tabs), as the header shows
    /// it: the rows follow when the worker has sorted them.
    pub sort: Option<Sort>,
    /// The order the rows are in.
    pub(super) applied: Option<Sort>,
    /// When the sort that the worker is busy with was asked for.
    pub(super) sort_out: Option<Instant>,
    /// Selected block of cells in the shown result.
    pub selection: Option<GridSelection>,
    /// [`App::settings_number`] when the last run was asked for, and that of
    /// the run the results are from.
    pub(super) asked_with: u64,
    pub(super) loaded_with: u64,
    /// Changes whenever the shown rows change (new run, result, sort), so
    /// anything holding row/column positions can tell it is out of date.
    pub generation: u64,
    pub(super) shown_columns: ShownColumns,
}

/// What the grid needs in every frame to know of the columns of the shown
/// result: see [`App::keep_columns`].
#[derive(Default)]
pub(super) struct ShownColumns {
    /// What it was worked out for.
    pub of: Option<ShownFor>,
    pub places: Columns,
    pub links: Vec<Option<ColumnLink>>,
}

/// With another one of these, [`ShownColumns`] can be different.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct ShownFor {
    pub generation: u64,
    pub result: usize,
    pub font: Font,
    /// Which foreign keys of the connection are known.
    pub keys: Option<(u64, u64)>,
}

/// Before this a sort or an analysis is not shown to be busy: that would only
/// flicker.
pub(super) const TAKES_LONG: Duration = Duration::from_millis(150);

impl QueryState {
    pub(super) fn start(&mut self) {
        self.start_beside(Doing::Run);
        self.error = None;
        self.clear_sort();
    }

    /// What the last run failed with, as the server said it.
    pub fn error_text(&self) -> Option<&str> {
        self.error.as_ref().map(|e| e.said.message.as_str())
    }

    /// Whether there are rows to see, also while a run goes on.
    pub fn shows_rows(&self) -> bool {
        !self.running || !matches!(self.doing, Doing::Run | Doing::Load)
    }

    /// Whether the tab shows that a run goes on.
    pub fn shows_busy(&self, now: Instant) -> bool {
        let quiet = matches!(self.doing, Doing::Load | Doing::Reload { .. })
            && self
                .started
                .is_some_and(|s| now.saturating_duration_since(s) < QUIET_LOAD);
        self.running && !quiet
    }

    /// The query of the results when there are rows that are not loaded, and it
    /// can be asked for them.
    pub fn unread(&self) -> Option<&Ran> {
        let ran = self.ran.as_ref().filter(|_| self.error.is_none())?;
        ran.has_unread(&self.results).then_some(ran)
    }

    /// What to ask when the end of the loaded rows comes near.
    pub(super) fn wants_more(&self) -> Option<Ran> {
        // Sorted here, new rows would come in between.
        if self.running || self.sort.is_some() || self.scroll.y <= 0.0 {
            return None;
        }
        let more = self.unread()?.more()?;
        let seen = (self.scroll.y + self.scroll.height) / ROW_HEIGHT;
        (seen * 2.0 > self.results[0].rows.len() as f32).then_some(more)
    }

    /// Whether scrolling will get more.
    pub fn grows(&self) -> bool {
        self.sort.is_none() && self.unread().is_some_and(|r| r.more().is_some())
    }

    /// Starts a run that keeps the results.
    pub(super) fn start_beside(&mut self, doing: Doing) {
        self.running = true;
        self.started = Some(Instant::now());
        self.first = None;
        self.doing = doing;
    }

    /// Brings what the screen says about an export up to date.
    pub(super) fn tick_export(&mut self, motion: Motion) {
        if let (Doing::Export(export), Some(started)) = (&mut self.doing, self.started) {
            export.tick(
                motion.now.saturating_duration_since(started),
                motion.enabled,
            );
        }
    }

    /// Shows the first rows of the run, when there are new ones.
    pub(super) fn show_first(&mut self, now: Instant) -> bool {
        let set = self.first.as_ref().filter(|_| self.running);
        let Some(set) = set.and_then(|first| first.take()) else {
            return false;
        };
        // More of the same rows.
        let more = matches!(self.doing, Doing::Rest);
        let selection = self.selection.filter(|_| more);
        if !more {
            self.selected = 0;
            self.scroll = GridScroll::default();
            self.finished = Some(now);
        }
        self.set_results(vec![set].into());
        self.selection = selection;
        self.doing = Doing::Rest;
        true
    }

    /// The shown rows changed: positions held elsewhere are no longer valid.
    pub(super) fn changed(&mut self) {
        self.selection = None;
        self.generation += 1;
    }

    /// Shows result set `i` of a script, in server order.
    pub(super) fn show_result(&mut self, i: usize) {
        self.clear_sort();
        self.selected = i;
    }

    /// Replaces the results with those of a finished run.
    pub(super) fn set_results(&mut self, results: Results) {
        self.results = results.sets;
        self.databases = results.databases;
        self.sort = None;
        self.applied = None;
        self.loaded_with = self.asked_with;
        self.changed();
    }

    /// Whether there are rows to see from before the settings that have this
    /// number.
    pub(super) fn shows_other_than(&self, settings: u64) -> bool {
        let shown = self.shows_rows() && self.error.is_none() && !self.results.is_empty();
        shown && self.loaded_with != settings
    }

    /// Index of the result that is shown.
    pub(super) fn selected_index(&self) -> usize {
        self.selected.min(self.results.len().saturating_sub(1))
    }

    /// The rows to sort now, and how: those of the shown result, unless they are
    /// in the order of the header or the worker is still busy with a sort.
    pub(super) fn next_job(&self) -> Option<(Rows, Sort)> {
        let sort = self.sort.filter(|_| self.sort != self.applied)?;
        let rows = &self.selected_result()?.rows;
        self.sort_out.is_none().then(|| (rows.clone(), sort))
    }

    /// Shows the rows as the worker sorted them.
    pub(super) fn apply_sort(&mut self, sort: Sort, rows: Rows) {
        self.reorder(|_| rows);
        self.applied = Some(sort);
    }

    /// Forgets the client-side sort, putting the shown result back in server order.
    pub(super) fn clear_sort(&mut self) {
        self.reorder(Rows::unsorted);
        self.sort = None;
        self.applied = None;
    }

    fn reorder(&mut self, order: impl FnOnce(&Rows) -> Rows) {
        let i = self.selected_index();
        if let Some(rs) = self.results.get_mut(i) {
            let rows = order(&rs.rows);
            // An export that is still reading the old order keeps it.
            Arc::make_mut(rs).rows = rows;
        }
        self.changed();
    }

    /// Whether the rows have not followed the header for so long that it has to
    /// show that.
    pub fn sort_takes_long(&self, now: Instant) -> bool {
        let long = |out| now.saturating_duration_since(out) >= TAKES_LONG;
        self.sort != self.applied && self.sort_out.is_some_and(long)
    }

    /// Foreign key link of each column of the shown result, while the tab is in view.
    pub fn links(&self) -> &[Option<ColumnLink>] {
        &self.shown_columns.links
    }

    /// Where the columns of the shown result are, while the tab is in view.
    pub(crate) fn columns(&self) -> &Columns {
        &self.shown_columns.places
    }

    pub fn selected_result(&self) -> Option<&Arc<ResultSet>> {
        self.results.get(self.selected_index())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use datadam_core::domain::Cell;
    use datadam_core::testing::with_off_ui;

    /// The shown rows as the worker sorts them.
    fn sorted(q: &QueryState, sort: Sort) -> Rows {
        with_off_ui(|off| q.results[0].rows.sorted(sort, off))
    }

    #[test]
    pub(super) fn sorting_clears_selection() {
        let mut q = QueryState {
            results: vec![Arc::new(ResultSet {
                columns: vec![datadam_core::domain::ColumnMeta {
                    name: "a".into(),
                    type_name: "INT".into(),
                    origin: None,
                }],
                rows: vec![vec![Cell::Text("2".into())], vec![Cell::Text("1".into())]].into(),
                truncated: false,
                affected_rows: 0,
                last_insert_id: None,
                elapsed: Default::default(),
            })],
            selection: Some(GridSelection {
                anchor: (0, 0),
                focus: (1, 0),
                dragging: false,
            }),
            ..QueryState::default()
        };
        let sort = Sort {
            column: 0,
            descending: false,
        };
        q.apply_sort(sort, sorted(&q, sort));
        assert_eq!(q.selection, None);
        q.selection = Some(GridSelection {
            anchor: (0, 0),
            focus: (0, 0),
            dragging: false,
        });
        q.start();
        assert_eq!(q.selection, None, "a new run clears it too");
    }

    #[test]
    pub(super) fn every_result_change_bumps_the_generation() {
        let mut q = QueryState {
            results: vec![Arc::new(ResultSet {
                columns: vec![datadam_core::domain::ColumnMeta {
                    name: "a".into(),
                    type_name: "INT".into(),
                    origin: None,
                }],
                rows: vec![vec![Cell::Text("1".into())]].into(),
                truncated: false,
                affected_rows: 0,
                last_insert_id: None,
                elapsed: Default::default(),
            })],
            ..QueryState::default()
        };
        let mut seen = vec![q.generation];
        let sort = Sort {
            column: 0,
            descending: true,
        };
        q.apply_sort(sort, sorted(&q, sort));
        seen.push(q.generation);
        q.clear_sort();
        seen.push(q.generation);
        q.start();
        seen.push(q.generation);
        q.show_result(0);
        seen.push(q.generation);
        q.set_results(Results::default());
        seen.push(q.generation);
        let mut unique = seen.clone();
        unique.dedup();
        assert_eq!(unique, seen, "each change gets a new generation: {seen:?}");
    }
}
