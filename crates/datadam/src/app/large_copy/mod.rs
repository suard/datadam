//! Asking first before all rows of a very large table go to the clipboard:
//! what is there has to fit in the memory of the computer.

use super::*;

mod view;
pub(crate) use view::view;

/// With more rows than this Datadam asks first.
const LARGE: u64 = 100_000;

#[derive(Debug, Clone)]
pub enum LargeCopyMessage {
    /// Go ahead.
    Confirm,
    Cancel,
}

/// A copy that the user is asked about, in `App::large_copy`.
#[derive(Clone, Debug)]
pub struct LargeCopy {
    pub tab: TabId,
    /// About how many rows the table has, as the server estimates.
    pub rows: u64,
    /// It is of the rows that match WHERE: at most that many.
    pub filtered: bool,
    /// The query that gives them, and nothing else.
    sql: Arc<Script>,
    /// It was asked for in the export dialog, which stays open meanwhile.
    from_dialog: bool,
}

impl App {
    /// Asks first when a copy of all rows of this tab is a very large one;
    /// returns whether it asked (and so must not go ahead yet).
    pub(super) fn ask_before_large_copy(&mut self, tab: TabId, from_dialog: bool) -> bool {
        let Some(asked) = self.find_large_copy(tab, from_dialog) else {
            return false;
        };
        self.large_copy = Some(asked);
        self.questions_asked += 1;
        self.animate(300);
        true
    }

    fn find_large_copy(&self, tab: TabId, from_dialog: bool) -> Option<LargeCopy> {
        let conn = self.tab(tab)?.conn;
        let d = self.data_tab(tab)?;
        // Rows that are all loaded are in the memory already, and without the
        // query no others come.
        if self.only_loaded(tab).is_some() {
            return None;
        }
        let sql = d.query.unread()?.sql.clone();
        let rows = self.table_estimate(conn, &d.database, &d.table)?;
        (rows > LARGE).then(|| LargeCopy {
            tab,
            rows,
            filtered: !d.loads.shown.filter.trim().is_empty(),
            sql,
            from_dialog,
        })
    }

    /// Takes the question away once the tab is gone or has other rows.
    pub(super) fn close_stale_large_copy(&mut self) {
        let Some(asked) = &self.large_copy else {
            return;
        };
        let query = self.tab(asked.tab).and_then(|t| t.kind.query());
        let ran = query.and_then(|q| q.ran.as_ref());
        if ran.is_none_or(|ran| !Arc::ptr_eq(&ran.sql, &asked.sql))
            || (asked.from_dialog && self.export_dialog.is_none())
        {
            self.large_copy = None;
        }
    }

    pub(super) fn large_copy_message(&mut self, message: LargeCopyMessage) -> Task<Message> {
        let asked = self.large_copy.take();
        match (message, asked) {
            (LargeCopyMessage::Confirm, Some(asked)) if asked.from_dialog => {
                self.export_chosen(ExportMessage::Copy)
            }
            (LargeCopyMessage::Confirm, Some(asked)) => self.copy_all_rows(asked.tab),
            (LargeCopyMessage::Confirm, None) | (LargeCopyMessage::Cancel, _) => Task::none(),
        }
    }
}
