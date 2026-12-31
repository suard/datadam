//! The filter above the navigator. It looks in the lists that are loaded, and
//! never loads one.

use super::navigator::{Change, Hold, Place};
use super::tree::place_at_top;
use super::*;

/// The same for a capital and a small letter, wherever it is in a word.
fn folded_case(text: &str) -> String {
    text.chars().flat_map(char::to_lowercase).collect()
}

/// Whether a name has this text, from [`App::wanted`]. Nearly all names are plain
/// ASCII: those are not copied, as there can be many thousands.
fn has(name: &str, wanted: &str) -> bool {
    if !name.is_ascii() {
        return folded_case(name).contains(wanted);
    }
    let mut parts = name.as_bytes().windows(wanted.len().max(1));
    parts.any(|part| part.eq_ignore_ascii_case(wanted.as_bytes()))
}

/// The places of the tables with this text in their name.
fn keep(tables: &[TableInfo], wanted: &str) -> Vec<usize> {
    let found = |t: &TableInfo| has(&t.name, wanted);
    let tables = tables.iter().enumerate();
    tables.filter(|(_, t)| found(t)).map(|(i, _)| i).collect()
}

impl App {
    /// Whether there is something to filter by: spaces do not count.
    pub(super) fn is_filtering(&self) -> bool {
        !self.nav_filter.trim().is_empty()
    }

    fn wanted(&self) -> String {
        folded_case(self.nav_filter.trim())
    }

    /// Finds the matches in a list that arrives. Those in other lists stay.
    pub(super) fn filter_list(&mut self, id: ConnId, database: &str, tables: &[TableInfo]) {
        if self.is_filtering() {
            let kept = keep(tables, &self.wanted());
            if kept.is_empty() {
                self.keep_selected(Node::Db(id, database.into()));
            }
            let state = self.conns.entry(id).or_default();
            state.kept.insert(database.into(), kept);
        }
    }

    /// Has a selected database stay without a match, open or closed as it is.
    fn keep_selected(&mut self, node: Node) {
        if self.selected.as_ref() == Some(&node) {
            if !self.is_open(&node) {
                self.filter_folded.insert(node.clone());
            }
            self.filter_opened.insert(node);
        }
    }

    /// The open databases without their tables yet. The user waits for those, so
    /// they stay when no table matches, as one opened during the filter does.
    fn keep_loading(&mut self) {
        let loads = |node: &&Node| match node {
            Node::Db(id, db) => self.conns.get(id).is_some_and(|state| {
                state.is_connected() && !matches!(state.tables.get(db), Some(Load::Ready(_)))
            }),
            _ => false,
        };
        let loading: Vec<Node> = self.expanded.iter().filter(loads).cloned().collect();
        self.filter_opened.extend(loading);
    }

    fn filter_all(&mut self) {
        let (filtering, wanted) = (self.is_filtering(), self.wanted());
        for state in self.conns.values_mut() {
            if !filtering {
                state.kept.clear();
                continue;
            }
            let tables = &state.tables;
            let loaded = |db: &String| matches!(tables.get(db), Some(Load::Ready(_)));
            state.kept.retain(|db, _| loaded(db));
            for (database, tables) in tables {
                if let Load::Ready(tables) = tables {
                    let found = keep(tables, &wanted);
                    // The name is there already after the first letter.
                    match state.kept.get_mut(database) {
                        Some(kept) => *kept = found,
                        None => {
                            state.kept.insert(database.clone(), found);
                        }
                    }
                }
            }
        }
    }

    /// The places of the tables that the filter keeps in the list of a loaded
    /// database. `None` without a filter, or when it is not loaded.
    pub fn kept_tables(&self, id: ConnId, database: &str) -> Option<&[usize]> {
        if !self.is_filtering() {
            return None;
        }
        let state = self.conns.get(&id).filter(|s| s.is_connected())?;
        match state.tables.get(database)? {
            Load::Ready(_) => Some(state.kept.get(database).map_or(&[], Vec::as_slice)),
            _ => None,
        }
    }

    /// Whether a database is loaded, and the filter keeps none of its tables.
    pub(super) fn has_no_match(&self, id: ConnId, database: &str) -> bool {
        self.kept_tables(id, database).is_some_and(<[_]>::is_empty)
    }

    /// Whether the filter keeps a table of this database, or of any without one.
    pub(super) fn has_match_in(&self, id: ConnId, database: Option<&str>) -> bool {
        if !self.is_filtering() {
            return false;
        }
        let has = |db: &str| self.kept_tables(id, db).is_some_and(|k| !k.is_empty());
        match database {
            Some(db) => has(db),
            None => {
                let databases = self.conns.get(&id).map_or(&[][..], |s| s.database_names());
                databases.iter().any(|db| has(db))
            }
        }
    }

    /// Whether there is a filter that no loaded table matches.
    pub fn finds_nothing(&self) -> bool {
        let connections = &self.config.connections;
        let has = |c: &ConnectionConfig| self.has_match_in(c.id, None);
        self.is_filtering() && !connections.iter().any(has)
    }

    /// What connects or loads while there is a filter stays open after it, if it is
    /// open now: that can be only because of a match, or by hand.
    pub(super) fn keep_open(&mut self, node: &Node) {
        if self.is_filtering() {
            for node in [Some(node.clone()), parent_of(node)].into_iter().flatten() {
                if self.is_open(&node) {
                    self.expanded.insert(node);
                }
            }
        }
    }

    pub(super) fn set_filter(&mut self, text: String) -> Task<Message> {
        if text.trim() == self.nav_filter.trim() {
            self.nav_filter = text;
            return Task::none();
        }
        if let Some(selected) = self.selected.clone() {
            self.hold_view(&selected, Change::Replaced);
        }
        self.nav_filter = text;
        self.filter_folded.clear();
        self.filter_opened.clear();
        // The tree is there at once.
        self.folds.clear();
        self.filter_all();
        if self.is_filtering() {
            self.keep_loading();
        } else {
            self.open_to_selected();
        }
        self.place_filtered();
        Task::none()
    }

    /// Opens what the selected row is below, if that row is still there.
    fn open_to_selected(&mut self) {
        let Some(selected) = self.selected.clone() else {
            return;
        };
        let (Node::Conn(id) | Node::Db(id, _) | Node::Table(id, ..)) = &selected;
        let Some(state) = self.conns.get(id).filter(|s| s.is_connected()) else {
            return;
        };
        let has_database = |db: &String| state.database_names().contains(db);
        let there = match &selected {
            Node::Conn(_) => true,
            Node::Db(_, db) => has_database(db),
            Node::Table(_, db, table) => {
                let tables = state.tables.get(db);
                let has = |t: &Vec<TableInfo>| t.iter().any(|t| t.name == *table);
                has_database(db) && matches!(tables, Some(Load::Ready(t)) if has(t))
            }
        };
        if there {
            let above = std::iter::successors(parent_of(&selected), parent_of);
            self.expanded.extend(above);
        }
    }

    /// Keeps the selected row in view, where it was if it was in view. When the
    /// filter hides it, the first match is.
    fn place_filtered(&mut self) {
        let height = self.nav_view.size.height;
        if height <= 0.0 {
            return;
        }
        let tree = self.tree(self.nav_width());
        let selected = self.selected.as_ref();
        if tree.rows.iter().any(|r| r.is(selected)) {
            let held = match &self.nav_place {
                Some(Place::Hold(hold)) => Some(hold.node()) == selected,
                _ => false,
            };
            if !held {
                self.reveal_selected();
            }
            return;
        }
        let mut nodes = tree.rows.iter().filter_map(|r| Some((r.node()?, r)));
        if self.is_filtering()
            && let Some((node, row)) = nodes.find(|(n, _)| matches!(n, NodeRef::Table(..)))
        {
            // Below the rows that stay, if it does not fit without scrolling.
            let at = match row.top + row.height <= height {
                true => row.top,
                false => place_at_top(row),
            };
            self.set_nav_place(Some(Place::Hold(Hold::at(node.to_node(), at))));
        }
    }

    pub(super) fn focus_filter(&mut self) -> Task<Message> {
        if self.modal_open() || self.active_pane() != ActivePane::Navigator {
            return Task::none();
        }
        let focus = || {
            Task::done(Message::PaneClicked(ActivePane::Navigator))
                .chain(operation::focus(ui::navigator::filter_id()))
        };
        match self.active_tab {
            // Without rows the navigator counts as active, also when a field of the
            // tab has the keyboard. Only the widgets know that.
            Some(tab) if self.data_tab(tab).is_some() => iced::advanced::widget::operate(
                ui::focus::which_focused(ui::tabs::data_fields(tab).into()),
            )
            .then(move |field| match field {
                Some(_) => Task::none(),
                None => focus(),
            }),
            _ => focus(),
        }
    }

    /// Escape: iced already took the focus away from the field.
    pub(super) fn clear_filter(&mut self) -> Task<Message> {
        self.set_filter(String::new())
            .chain(operation::focus(ui::navigator::filter_id()))
    }

    /// Down in the field: to the first match, or to what it is folded away in.
    /// Without a filter to the selected row, or the first one.
    pub(super) fn leave_filter_down(&mut self) -> Task<Message> {
        let tree = self.tree_after_folds(f32::INFINITY);
        let mut nodes = tree.rows.iter().filter_map(TreeRow::node);
        let to = if self.is_filtering() {
            let table = nodes.find(|n| matches!(n, NodeRef::Table(..)));
            table.or_else(|| {
                let mut nodes = tree.rows.iter().filter_map(TreeRow::node);
                nodes.find(|n| {
                    let matches = match n {
                        NodeRef::Conn(id) => self.has_match_in(*id, None),
                        NodeRef::Db(id, db) => self.has_match_in(*id, Some(db)),
                        NodeRef::Table(..) => false,
                    };
                    matches && !self.is_open(&n.to_node())
                })
            })
        } else {
            let selected = tree.rows.iter().find(|r| r.is(self.selected.as_ref()));
            selected.and_then(TreeRow::node).or_else(|| nodes.next())
        };
        let Some(to) = to.map(NodeRef::to_node) else {
            return Task::none();
        };
        self.select(to);
        self.reveal_selected();
        iced::advanced::widget::operate(iced::advanced::widget::operation::focusable::unfocus())
    }
}

#[cfg(test)]
mod tests {
    use super::{folded_case, has};

    #[test]
    fn a_name_is_found_in_any_case() {
        for (name, text, found) in [
            ("Customer_Orders", "ORDER", true),
            ("customer", "customers", false),
            ("customer", "é", false),
            ("Café", "FÉ", true),
            ("ÅNGSTRÖM", "ström", true),
            ("a", "a", true),
            ("", "a", false),
        ] {
            assert_eq!(has(name, &folded_case(text)), found, "{name}, {text}");
        }
    }
}
