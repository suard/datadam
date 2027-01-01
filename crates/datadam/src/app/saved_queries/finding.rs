//! The window to find a saved query, for all connections, and to open, rename or
//! delete it there.

use iced::mouse::ScrollDelta;

use super::*;
use datadam_core::domain::ConnectionMode;
use datadam_core::usecase::saved_queries::find;

pub const ROW_HEIGHT: f32 = 28.0;
/// What the window needs besides the rows, with some of the window around it.
const AROUND: f32 = 310.0;

/// How many rows a list has in a window this high.
pub(super) fn visible_rows(height: f32) -> usize {
    (((height - AROUND) / ROW_HEIGHT) as usize).clamp(4, 12)
}

#[derive(Debug, Clone)]
pub enum FindMessage {
    Typed(String),
    Move(FindStep),
    Scroll(ScrollDelta),
    /// Chooses this row.
    Choose(usize),
    /// Opens what is chosen: on its own connection, or the connection that is
    /// chosen for it.
    Open,
    /// Asks on which other connection to open it.
    OpenElsewhere,
    Rename,
    RenameTo(String),
    SaveRename,
    Delete,
    DeleteNow,
    /// Back to the list, or closes the window.
    Back,
}

/// How far a key moves in a list. It stops at the ends.
#[derive(Debug, Clone, Copy)]
pub enum FindStep {
    Up,
    Down,
    PageUp,
    PageDown,
}

/// A list that is filtered by what is typed above it.
#[derive(Default)]
pub struct Choices {
    pub typed: String,
    /// The places of what is found, in the order of the list.
    pub found: Vec<usize>,
    /// A place in `found`.
    pub chosen: usize,
    /// The first row in view.
    top: f32,
}

impl Choices {
    pub fn first(&self) -> usize {
        self.top.round() as usize
    }

    /// What is chosen, by its place in all there is.
    pub fn at(&self) -> Option<usize> {
        self.found.get(self.chosen).copied()
    }

    fn choose(&mut self, chosen: usize, visible: usize) {
        self.chosen = chosen.min(self.found.len().saturating_sub(1));
        let at = self.chosen as f32;
        let least = (at + 1.0 - visible as f32).max(0.0);
        self.top = self.top.clamp(least, at);
    }

    fn go(&mut self, step: FindStep, visible: usize) {
        let to = match step {
            FindStep::Up => self.chosen.saturating_sub(1),
            FindStep::Down => self.chosen + 1,
            FindStep::PageUp => self.chosen.saturating_sub(visible),
            FindStep::PageDown => self.chosen + visible,
        };
        self.choose(to, visible);
    }

    fn scroll(&mut self, delta: ScrollDelta, visible: usize) {
        let rows = match delta {
            ScrollDelta::Lines { y, .. } => -y * 2.0,
            ScrollDelta::Pixels { y, .. } => -y / ROW_HEIGHT,
        };
        let most = self.found.len().saturating_sub(visible);
        self.top = (self.top + rows).clamp(0.0, most as f32);
    }
}

/// What the window does for the chosen query.
pub enum Doing {
    Finding,
    /// Choosing another connection for it.
    Elsewhere(Elsewhere),
    Renaming {
        id: QueryId,
        name: String,
        problem: Option<String>,
        /// The change, until its answer.
        saving: Option<u64>,
    },
    Deleting(QueryId),
}

pub struct Elsewhere {
    pub query: SavedQuery,
    /// Why it can't be opened on its own connection.
    pub why: Option<&'static str>,
    pub conns: Vec<ConnId>,
    pub list: Choices,
}

pub struct Finding {
    /// The list that was asked for last: only that answer counts.
    number: u64,
    pub queries: Load<Arc<Vec<SavedQuery>>>,
    pub list: Choices,
    /// The query to choose once the list is read again.
    keep: Option<QueryId>,
    /// Enter was pressed before the list was there; with `true` to open it on
    /// another connection.
    enter: Option<bool>,
    pub doing: Doing,
    pub opened: Instant,
}

impl Finding {
    fn all(&self) -> &[SavedQuery] {
        match &self.queries {
            Load::Ready(queries) => queries,
            _ => &[],
        }
    }

    pub fn chosen(&self) -> Option<&SavedQuery> {
        self.all().get(self.list.at()?)
    }

    fn is_busy(&self) -> bool {
        matches!(
            &self.doing,
            Doing::Renaming {
                saving: Some(_),
                ..
            }
        )
    }
}

/// What this window knows of the connection of a saved query.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Standing {
    Here(ConnectionMode),
    Deleted,
    Unknown,
}

pub fn find_input_id() -> Id {
    Id::from("find-saved-query")
}

impl App {
    pub(super) fn open_finding(&mut self) {
        if self.modal_open() || self.is_leaving() {
            return;
        }
        self.fk_peek = None;
        let number = self.list_queries();
        self.queries.finding = Some(Finding {
            number,
            queries: Load::Loading,
            list: Choices::default(),
            keep: None,
            enter: None,
            doing: Doing::Finding,
            opened: self.motion.now,
        });
        self.animate(300);
        self.focus_finding();
    }

    /// They are read each time: another window can have changed them.
    fn list_queries(&mut self) -> u64 {
        let number = self.next_number();
        self.send(Request::ListQueries { number });
        number
    }

    fn focus_finding(&mut self) {
        let focus = operation::focus(find_input_id());
        self.tasks
            .push(focus.chain(operation::select_all(find_input_id())));
    }

    pub(crate) fn standing(&self, query: &SavedQuery) -> Standing {
        match self.config.get(query.conn) {
            _ if query.conn_deleted => Standing::Deleted,
            Some(config) => Standing::Here(config.mode),
            None => Standing::Unknown,
        }
    }

    pub(in crate::app) fn queries_listed(
        &mut self,
        number: u64,
        result: Result<Arc<Vec<SavedQuery>>, String>,
    ) {
        if self.queries_counted(number, &result) {
            self.worker.free(result);
            return;
        }
        let Some(finding) = self.queries.finding.as_mut().filter(|f| f.number == number) else {
            // It can be long.
            self.worker.free(result);
            return;
        };
        let queries = match result {
            Ok(queries) => Load::Ready(queries),
            Err(e) => Load::Failed(e),
        };
        let old = std::mem::replace(&mut finding.queries, queries);
        let (keep, enter) = (finding.keep.take(), finding.enter.take());
        let error = match &finding.queries {
            Load::Failed(e) => Some(format!("The saved queries could not be read: {e}")),
            _ => None,
        };
        self.worker.free(old);
        if let Some(error) = error {
            self.log(error);
        }
        self.find_queries(keep);
        match enter {
            Some(false) => self.open_chosen(),
            Some(true) => self.choose_elsewhere(None),
            None => {}
        }
    }

    /// Finds what was typed. Chooses this query, or the first.
    fn find_queries(&mut self, keep: Option<QueryId>) {
        let visible = self.visible_rows();
        let Some(finding) = &mut self.queries.finding else {
            return;
        };
        let Load::Ready(queries) = &finding.queries else {
            return;
        };
        let names: HashMap<ConnId, String> = self
            .config
            .connections
            .iter()
            .map(|c| (c.id, c.display_name()))
            .collect();
        let name = |query| shown_name(&names, query);
        let list = &mut finding.list;
        list.found = find(queries, name, &list.typed);
        let kept = list
            .found
            .iter()
            .position(|&at| Some(queries[at].id) == keep);
        list.choose(kept.unwrap_or(0), visible);
    }

    fn visible_rows(&self) -> usize {
        visible_rows(self.pointer.bounds().height)
    }

    pub(super) fn find_message(&mut self, message: FindMessage) {
        let visible = self.visible_rows();
        let Some(finding) = self.queries.finding.as_mut().filter(|f| !f.is_busy()) else {
            return;
        };
        // The list that has the keyboard.
        let list = match &mut finding.doing {
            Doing::Finding => Some(&mut finding.list),
            Doing::Elsewhere(elsewhere) => Some(&mut elsewhere.list),
            _ => None,
        };
        match (message, list) {
            (FindMessage::Typed(typed), Some(list)) => {
                list.typed = typed;
                self.filter();
            }
            (FindMessage::Move(step), Some(list)) => list.go(step, visible),
            (FindMessage::Scroll(delta), Some(list)) => list.scroll(delta, visible),
            (FindMessage::Choose(at), Some(list)) => {
                list.choose(at, visible);
                // The click took the keyboard from the field.
                self.tasks.push(operation::focus(find_input_id()));
            }
            (FindMessage::Open, Some(_)) => self.open_chosen(),
            (FindMessage::OpenElsewhere, Some(_)) => self.choose_elsewhere(None),
            (FindMessage::Rename, Some(_)) => self.ask_rename(),
            (FindMessage::RenameTo(to), _) => {
                if let Doing::Renaming { name, problem, .. } = &mut finding.doing {
                    *name = to;
                    *problem = None;
                }
            }
            (FindMessage::SaveRename, _) => self.rename_query(),
            (FindMessage::Delete, Some(_)) => {
                if let Some(id) = finding.chosen().map(|query| query.id) {
                    finding.doing = Doing::Deleting(id);
                    self.questions_asked += 1;
                }
            }
            (FindMessage::DeleteNow, _) => {
                if let Doing::Deleting(id) = finding.doing {
                    self.change_query(QueryChange::Delete { id }, vec![], Sending::Delete(id));
                    self.back_to_list();
                }
            }
            (FindMessage::Back, _) => self.leave_finding(),
            (_, None) => {}
        }
    }

    fn filter(&mut self) {
        let visible = self.visible_rows();
        let Some(finding) = &mut self.queries.finding else {
            return;
        };
        if let Doing::Elsewhere(elsewhere) = &mut finding.doing {
            let typed = elsewhere.list.typed.to_lowercase();
            let words: Vec<&str> = typed.split_whitespace().collect();
            let has_all = |id: &ConnId| {
                let Some(config) = self.config.get(*id) else {
                    return false;
                };
                let text = format!("{}\n{}", config.display_name(), config.server());
                let text = text.to_lowercase();
                words.iter().all(|word| text.contains(word))
            };
            let found = elsewhere.conns.iter().enumerate();
            elsewhere.list.found = found
                .filter(|(_, id)| has_all(id))
                .map(|(at, _)| at)
                .collect();
            elsewhere.list.choose(0, visible);
            return;
        }
        self.find_queries(None);
    }

    /// Opens what is chosen on its own connection, or on the one that is chosen for
    /// it.
    fn open_chosen(&mut self) {
        let Some(finding) = &mut self.queries.finding else {
            return;
        };
        if let Doing::Elsewhere(elsewhere) = &finding.doing {
            let conn = elsewhere.list.at().map(|at| elsewhere.conns[at]);
            if let Some(conn) = conn {
                let query = elsewhere.query.clone();
                self.close_finding();
                self.open_query(query, conn);
            }
            return;
        }
        if matches!(finding.queries, Load::Loading) {
            finding.enter = Some(false);
            return;
        }
        let Some(query) = finding.chosen().cloned() else {
            return;
        };
        match self.standing(&query) {
            Standing::Here(_) => {
                self.close_finding();
                let conn = query.conn;
                self.open_query(query, conn);
            }
            Standing::Deleted => self.choose_elsewhere(Some(
                "Its connection was deleted. Saving it on another one makes that its connection.",
            )),
            Standing::Unknown => self.choose_elsewhere(Some(
                "Its connection was not found. It keeps that connection, also when you save it.",
            )),
        }
    }

    /// Asks on which other connection to open it. `why` it has to be another one.
    fn choose_elsewhere(&mut self, why: Option<&'static str>) {
        let Some(finding) = &mut self.queries.finding else {
            return;
        };
        if !matches!(finding.doing, Doing::Finding) {
            return;
        }
        if matches!(finding.queries, Load::Loading) {
            finding.enter = Some(true);
            return;
        }
        let Some(query) = finding.chosen().cloned() else {
            return;
        };
        let others = self.config.connections.iter().map(|c| c.id);
        let own = query.conn;
        finding.doing = Doing::Elsewhere(Elsewhere {
            query,
            why,
            conns: others.filter(|id| *id != own).collect(),
            list: Choices::default(),
        });
        self.filter();
        self.focus_finding();
    }

    fn ask_rename(&mut self) {
        let Some(finding) = &mut self.queries.finding else {
            return;
        };
        let Some(query) = finding.chosen() else {
            return;
        };
        finding.doing = Doing::Renaming {
            id: query.id,
            name: query.name.clone(),
            problem: None,
            saving: None,
        };
        self.focus_query_name();
    }

    fn rename_query(&mut self) {
        let Some(finding) = &mut self.queries.finding else {
            return;
        };
        let Doing::Renaming { id, name, .. } = &finding.doing else {
            return;
        };
        if !is_name(name) {
            return;
        }
        let (id, name) = (*id, name.trim().to_owned());
        let sending = Sending::Rename(name.clone());
        let number = self.change_query(QueryChange::Rename { id, name }, vec![], sending);
        if let Some(finding) = &mut self.queries.finding
            && let Doing::Renaming { saving, .. } = &mut finding.doing
        {
            *saving = Some(number);
        }
    }

    pub(super) fn query_renamed(
        &mut self,
        number: u64,
        name: &str,
        result: Result<Option<SavedQuery>, ChangeFailed>,
    ) {
        let finding = self.queries.finding.as_mut();
        let doing = finding.map(|f| &mut f.doing).filter(
            |doing| matches!(doing, Doing::Renaming { saving: Some(n), .. } if *n == number),
        );
        let gone = ChangeFailed::Store(QueryError::Refused(QueryRefused::Gone));
        match result {
            Err(e) if e != gone => {
                if let Some(Doing::Renaming {
                    problem, saving, ..
                }) = doing
                {
                    *problem = Some(format!("Not renamed: {e}"));
                    *saving = None;
                } else {
                    self.toast(ToastKind::Error, "Query not renamed", e.to_string());
                }
                self.log(format!("Renaming a saved query to {name} failed: {e}"));
                return;
            }
            Err(e) => self.toast(ToastKind::Error, "Query not renamed", e.to_string()),
            Ok(None) => {}
            Ok(Some(query)) => {
                self.log(format!("Saved query renamed to {}", query.name));
                for (title, slot) in self.tabs_with_query(query.id) {
                    title.clone_from(&query.name);
                    if let Some(saved) = slot {
                        saved.name.clone_from(&query.name);
                        // Another change is still to be told at the next save.
                        if saved.change + 1 == query.change {
                            saved.change = query.change;
                        }
                    }
                }
            }
        }
        if doing_rename(self.queries.finding.as_ref(), number) {
            self.back_to_list();
        }
        self.read_list_again();
    }

    pub(super) fn query_deleted(
        &mut self,
        id: QueryId,
        result: Result<Option<SavedQuery>, ChangeFailed>,
    ) {
        match result {
            Err(e) if e != ChangeFailed::Store(QueryError::Refused(QueryRefused::Gone)) => {
                self.log(format!("Deleting a saved query failed: {e}"));
                self.toast(ToastKind::Error, "Query not deleted", e.to_string());
            }
            _ => {
                self.log("Saved query deleted");
                for (title, slot) in self.tabs_with_query(id) {
                    *title = "SQL".into();
                    *slot = None;
                }
            }
        }
        self.read_list_again();
    }

    /// The titles of the tabs that have this query, and what they know of it.
    fn tabs_with_query(
        &mut self,
        id: QueryId,
    ) -> impl Iterator<Item = (&mut String, &mut Option<SavedIn>)> {
        self.tabs.iter_mut().filter_map(move |t| match &mut t.kind {
            TabKind::Sql(s) if s.saved.as_ref().is_some_and(|saved| saved.id == id) => {
                Some((&mut t.title, &mut s.saved))
            }
            _ => None,
        })
    }

    fn read_list_again(&mut self) {
        if self.queries.finding.is_none() {
            return;
        }
        let number = self.list_queries();
        if let Some(finding) = &mut self.queries.finding {
            finding.number = number;
            finding.keep = finding.chosen().map(|query| query.id);
        }
    }

    fn back_to_list(&mut self) {
        if let Some(finding) = &mut self.queries.finding {
            finding.doing = Doing::Finding;
            self.focus_finding();
        }
    }

    pub(super) fn leave_finding(&mut self) {
        match &self.queries.finding {
            Some(finding) if finding.is_busy() => {}
            Some(finding) if !matches!(finding.doing, Doing::Finding) => self.back_to_list(),
            _ => {
                self.close_finding();
                self.focus_below();
            }
        }
    }

    fn close_finding(&mut self) {
        if let Some(finding) = self.queries.finding.take() {
            self.worker.free(finding.queries);
        }
    }
}

fn doing_rename(finding: Option<&Finding>, number: u64) -> bool {
    finding.is_some_and(
        |f| matches!(&f.doing, Doing::Renaming { saving: Some(n), .. } if *n == number),
    )
}

/// The connection of a query as it is called now, or as it was.
fn shown_name<'q>(names: &'q HashMap<ConnId, String>, query: &'q SavedQuery) -> &'q str {
    let now = names.get(&query.conn).filter(|_| !query.conn_deleted);
    now.unwrap_or(&query.conn_name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_chosen_row_stays_in_view_and_scrolling_leaves_it() {
        let mut list = Choices {
            found: (0..20).collect(),
            ..Choices::default()
        };
        list.go(FindStep::Up, 5);
        assert_eq!((list.chosen, list.first()), (0, 0));
        for _ in 0..5 {
            list.go(FindStep::Down, 5);
        }
        assert_eq!((list.chosen, list.first()), (5, 1));
        list.go(FindStep::PageDown, 5);
        assert_eq!((list.chosen, list.first()), (10, 6));
        list.scroll(ScrollDelta::Lines { x: 0.0, y: 100.0 }, 5);
        assert_eq!((list.chosen, list.first()), (10, 0));
        for _ in 0..5 {
            list.go(FindStep::PageDown, 5);
        }
        assert_eq!((list.chosen, list.first()), (19, 15));
        list.scroll(ScrollDelta::Pixels { x: 0.0, y: -900.0 }, 5);
        assert_eq!(list.first(), 15);
        list.found.clear();
        list.go(FindStep::Down, 5);
        assert_eq!((list.chosen, list.first(), list.at()), (0, 0, None));
    }

    #[test]
    fn the_rows_fit_in_the_window() {
        assert_eq!(visible_rows(500.0), 6);
        assert_eq!(visible_rows(2_000.0), 12);
        assert_eq!(visible_rows(0.0), 4);
    }
}
