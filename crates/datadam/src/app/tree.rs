//! The tree of the navigator as one flat list of rows, each with its place:
//! what is drawn, and what the arrow keys walk through.

use std::ops::Range;

use super::navigator::Change;
use super::*;
use crate::ui::anim;
use crate::ui::navigator::error_height;

#[cfg(test)]
mod tests;

/// The height of a row.
pub const ROW: f32 = 24.0;
/// That of the button below a connection that failed.
const RETRY: f32 = 28.0;
/// How long a list takes to fold open or closed.
pub const FOLD_MS: u64 = 140;

/// A [`Node`] that copies no name: there can be a great many, and each frame
/// goes through all of them.
#[derive(Clone, Copy, Debug)]
pub enum NodeRef<'a> {
    Conn(ConnId),
    Db(ConnId, &'a str),
    Table(ConnId, &'a str, &'a TableInfo),
}

impl NodeRef<'_> {
    pub fn is(&self, node: &Node) -> bool {
        match (self, node) {
            (Self::Conn(id), Node::Conn(other)) => id == other,
            (Self::Db(id, db), Node::Db(other, name)) => id == other && db == name,
            (Self::Table(id, db, table), Node::Table(other, database, name)) => {
                table.name == *name && id == other && db == database
            }
            _ => false,
        }
    }

    pub fn to_node(self) -> Node {
        match self {
            Self::Conn(id) => Node::Conn(id),
            Self::Db(id, db) => Node::Db(id, db.into()),
            Self::Table(id, db, table) => Node::Table(id, db.into(), table.name.clone()),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub enum RowKind<'a> {
    Node(NodeRef<'a>),
    Busy(&'static str),
    Note(&'static str),
    /// All of it. The row shows as much as fits.
    Error(&'a str),
    Retry(ConnId),
}

#[derive(Clone, Copy, Debug)]
pub struct TreeRow<'a> {
    pub kind: RowKind<'a>,
    /// 0 for a connection.
    pub depth: usize,
    pub parent: Option<NodeRef<'a>>,
    pub top: f32,
    pub height: f32,
    /// How much of the height is not cut off by a list that folds. The next
    /// row starts right below this.
    pub shown: f32,
}

#[derive(Debug, Default)]
pub struct Tree<'a> {
    pub rows: Vec<TreeRow<'a>>,
    pub height: f32,
}

/// The line that shows which rows are below a node.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Line {
    /// The row of the node, in [`Tree::rows`].
    pub row: usize,
    pub top: f32,
    pub height: f32,
}

/// A node that opens or closes, from where it was at that moment.
#[derive(Clone, Copy, Debug)]
pub struct Fold {
    pub from: f32,
    /// The same for the arrow. It differs when a list arrives in an open node:
    /// that folds open from the height of "Loading…", but the arrow is there.
    pub arrow: f32,
    pub at: Instant,
}

/// Where in the view a row stays, below those of the levels above it.
pub(super) fn place_at_top(row: &TreeRow<'_>) -> f32 {
    row.depth as f32 * ROW
}

impl<'a> TreeRow<'a> {
    pub fn node(&self) -> Option<NodeRef<'a>> {
        match self.kind {
            RowKind::Node(node) => Some(node),
            _ => None,
        }
    }

    /// Whether it is the row of this node, if there is one.
    pub fn is(&self, node: Option<&Node>) -> bool {
        matches!((self.node(), node), (Some(own), Some(node)) if own.is(node))
    }
}

impl<'a> Tree<'a> {
    fn push(&mut self, kind: RowKind<'a>, depth: usize, parent: Option<NodeRef<'a>>, height: f32) {
        self.rows.push(TreeRow {
            kind,
            depth,
            parent,
            top: self.height,
            height,
            shown: height,
        });
        self.height += height;
    }

    /// Leaves `part` of the height of the rows from `first` on, in whole pixels:
    /// iced scrolls by those, and the rows below would shake against it.
    fn cut(&mut self, first: usize, part: f32) {
        let Some(top) = self.rows.get(first).map(|r| r.top) else {
            return;
        };
        let end = top + ((self.height - top) * part).round();
        let kept = self.rows[first..].partition_point(|r| r.top < end);
        self.rows.truncate(first + kept);
        if let Some(last) = self.rows[first..].last_mut() {
            last.shown = last.shown.min(end - last.top);
        }
        self.height = end;
    }

    /// The rows with a part in a view from `top` on.
    pub fn in_view(&self, top: f32, height: f32) -> Range<usize> {
        let first = self.rows.partition_point(|r| r.top + r.shown <= top);
        let count = self.rows[first..].partition_point(|r| r.top < top + height);
        first..first + count
    }

    /// The rows that stay at the top of a view from `top` on, and where in it.
    /// The next row of the same or a higher level pushes them up. The first covers
    /// the second.
    pub fn pinned(&self, top: f32) -> Vec<(usize, f32)> {
        let mut pinned = Vec::new();
        for line in self.lines() {
            let row = &self.rows[line.row];
            let place = place_at_top(row);
            let end = line.top + line.height;
            if row.top < top + place && end > top + place {
                pinned.push((line.row, place.min(end - top - ROW)));
            }
        }
        pinned
    }

    /// Where the list below a row ends, or the row itself without one.
    pub fn list_end(&self, row: usize) -> f32 {
        let own = &self.rows[row];
        let line = self.lines().into_iter().find(|l| l.row == row);
        line.map_or(own.top + own.shown, |l| l.top + l.height)
    }

    /// The lines of the nodes with rows below them.
    pub fn lines(&self) -> Vec<Line> {
        let mut lines = Vec::new();
        // The nodes of which the last row did not come yet.
        let mut open: Vec<usize> = Vec::new();
        let mut end = |row: usize, at: f32| {
            let top = self.rows[row].top + self.rows[row].shown;
            if at > top {
                let height = at - top;
                lines.push(Line { row, top, height });
            }
        };
        for (i, row) in self.rows.iter().enumerate() {
            while let Some(last) = open.pop_if(|o| self.rows[*o].depth >= row.depth) {
                end(last, row.top);
            }
            if matches!(row.kind, RowKind::Node(_)) {
                open.push(i);
            }
        }
        for last in open {
            end(last, self.height);
        }
        lines.sort_by_key(|l| l.row);
        lines
    }
}

/// A connection, or a database of it: what can be open.
type Level<'a> = (ConnId, Option<&'a str>);

fn level_of(node: &Node) -> Option<Level<'_>> {
    match node {
        Node::Conn(id) => Some((*id, None)),
        Node::Db(id, db) => Some((*id, Some(db))),
        Node::Table(..) => None,
    }
}

/// What the app remembers of a level.
#[derive(Clone, Copy, Default)]
struct Mark {
    expanded: bool,
    /// By hand, while there is a filter.
    opened: bool,
    closed: bool,
    fold: Option<Fold>,
}

/// The marks of all levels that have one. Looking for each database in the sets
/// of the app would copy its name.
type Marks<'a> = HashMap<Level<'a>, Mark>;

/// How a tree is built.
#[derive(Clone, Copy)]
struct Look {
    /// Only the height of an error depends on it.
    width: f32,
    /// In the middle of folding, or as it will be after that.
    folding: bool,
}

impl App {
    /// The rows as they are now, in the middle of folding too. With an infinite
    /// `width` an error is one line high; the rows are the same.
    pub fn tree(&self, width: f32) -> Tree<'_> {
        self.build(Look {
            width,
            folding: true,
        })
    }

    /// The rows as they will be when nothing folds anymore. The keys act on where
    /// the tree is going.
    pub(super) fn tree_after_folds(&self, width: f32) -> Tree<'_> {
        self.build(Look {
            width,
            folding: false,
        })
    }

    /// The navigator's items in the order it shows them: connections, the
    /// databases of an open connection, the tables of an open database. Lines
    /// that only say something (loading, errors) are not items. For tests: it
    /// copies every name.
    pub fn navigator_nodes(&self) -> Vec<Node> {
        let tree = self.tree_after_folds(f32::INFINITY);
        let nodes = tree.rows.iter().filter_map(TreeRow::node);
        nodes.map(NodeRef::to_node).collect()
    }

    fn marks(&self) -> Marks<'_> {
        let mut marks = Marks::new();
        for level in self.expanded.iter().filter_map(level_of) {
            marks.entry(level).or_default().expanded = true;
        }
        for level in self.filter_opened.iter().filter_map(level_of) {
            marks.entry(level).or_default().opened = true;
        }
        for level in self.filter_folded.iter().filter_map(level_of) {
            marks.entry(level).or_default().closed = true;
        }
        for (node, fold) in &self.folds {
            if let Some(level) = level_of(node) {
                marks.entry(level).or_default().fold = Some(*fold);
            }
        }
        marks
    }

    fn mark(&self, node: &Node) -> Mark {
        Mark {
            expanded: self.expanded.contains(node),
            opened: self.filter_opened.contains(node),
            closed: self.filter_folded.contains(node),
            fold: self.folds.get(node).copied(),
        }
    }

    fn build(&self, look: Look) -> Tree<'_> {
        let mut tree = Tree::default();
        let marks = self.marks();
        for connection in &self.config.connections {
            let id = connection.id;
            let mark = marks.get(&(id, None)).copied().unwrap_or_default();
            self.add(&mut tree, NodeRef::Conn(id), None, mark, (look, &marks));
        }
        tree
    }

    /// Adds a connection or a database, with what is below it.
    fn add<'a>(
        &'a self,
        tree: &mut Tree<'a>,
        node: NodeRef<'a>,
        parent: Option<NodeRef<'a>>,
        mark: Mark,
        how: (Look, &Marks<'_>),
    ) {
        let depth = usize::from(parent.is_some());
        tree.push(RowKind::Node(node), depth, parent, ROW);
        let level = match node {
            NodeRef::Conn(id) => (id, None),
            NodeRef::Db(id, db) => (id, Some(db)),
            NodeRef::Table(..) => return,
        };
        let open = self.opens(level, mark);
        let part = match how.0.folding {
            true => self.on_the_way(open, mark, |fold| fold.from),
            false => f32::from(open),
        };
        if part > 0.0 {
            let first = tree.rows.len();
            self.add_list(tree, node, how);
            if part < 1.0 {
                tree.cut(first, part);
            }
        }
    }

    /// Adds all that is below a node.
    fn add_list<'a>(
        &'a self,
        tree: &mut Tree<'a>,
        node: NodeRef<'a>,
        (look, marks): (Look, &Marks<'_>),
    ) {
        let (id, depth) = match node {
            NodeRef::Conn(id) => (id, 1),
            NodeRef::Db(id, _) => (id, 2),
            NodeRef::Table(..) => return,
        };
        let Some(state) = self.conns.get(&id) else {
            return;
        };
        let parent = Some(node);
        let busy = |tree: &mut Tree<'a>, what| tree.push(RowKind::Busy(what), depth, parent, ROW);
        let error = |tree: &mut Tree<'a>, e: &'a str| {
            // No need to measure it for the rows alone.
            let height = match look.width.is_finite() {
                true => error_height(e, depth, look.width),
                false => ROW,
            };
            tree.push(RowKind::Error(e), depth, parent, height);
        };
        match (node, &state.status) {
            (NodeRef::Table(..), _) | (_, ConnStatus::Disconnected) => {}
            (_, ConnStatus::Connecting) => busy(tree, "Connecting…"),
            (_, ConnStatus::Failed(e)) => {
                error(tree, e);
                tree.push(RowKind::Retry(id), depth, parent, RETRY);
            }
            (NodeRef::Conn(_), ConnStatus::Connected(_)) => match &state.databases {
                Load::Idle | Load::Loading => busy(tree, "Loading databases…"),
                Load::Failed(e) => error(tree, e),
                Load::Ready(databases) => {
                    for db in databases {
                        let mark = marks.get(&(id, Some(db.as_str())));
                        let mark = mark.copied().unwrap_or_default();
                        // Loaded without a match, and not opened by hand.
                        if mark.opened || !self.has_no_match(id, db) {
                            self.add(tree, NodeRef::Db(id, db), parent, mark, (look, marks));
                        }
                    }
                }
            },
            (NodeRef::Db(_, database), ConnStatus::Connected(_)) => {
                match state.tables.get(database) {
                    None | Some(Load::Idle | Load::Loading) => busy(tree, "Loading tables…"),
                    Some(Load::Failed(e)) => error(tree, e),
                    Some(Load::Ready(tables)) if tables.is_empty() => {
                        tree.push(RowKind::Note("(no tables)"), depth, parent, ROW);
                    }
                    Some(Load::Ready(tables)) => {
                        let mut add = |table: &'a TableInfo| {
                            let table = NodeRef::Table(id, database, table);
                            tree.push(RowKind::Node(table), depth, parent, ROW);
                        };
                        match self.kept_tables(id, database) {
                            Some(kept) => {
                                kept.iter().filter_map(|i| tables.get(*i)).for_each(add);
                            }
                            None => tables.iter().for_each(&mut add),
                        }
                    }
                }
            }
        }
    }

    /// How high the list below a connection or a database is when it is open.
    fn list_height(&self, node: &Node) -> f32 {
        let node = match node {
            Node::Conn(id) => NodeRef::Conn(*id),
            Node::Db(id, db) => NodeRef::Db(*id, db),
            Node::Table(..) => return 0.0,
        };
        let mut tree = Tree::default();
        let look = Look {
            width: f32::INFINITY,
            folding: true,
        };
        self.add_list(&mut tree, node, (look, &self.marks()));
        tree.height
    }

    /// Whether a node is open, or on its way there. A filter opens those with a
    /// match below them, until they are folded by hand.
    pub fn is_open(&self, node: &Node) -> bool {
        level_of(node).is_some_and(|level| self.opens(level, self.mark(node)))
    }

    fn opens(&self, (id, database): Level<'_>, mark: Mark) -> bool {
        !mark.closed && (mark.expanded || mark.opened || self.has_match_in(id, database))
    }

    /// How far a node is open now: 0 when it is closed, 1 when it is open.
    pub fn folded(&self, node: &Node) -> f32 {
        self.on_the_way(self.is_open(node), self.mark(node), |fold| fold.from)
    }

    /// The same for its arrow, that does not go back when a list arrives.
    pub fn arrow_turned(&self, node: &Node) -> f32 {
        self.on_the_way(self.is_open(node), self.mark(node), |fold| fold.arrow)
    }

    fn on_the_way(&self, open: bool, mark: Mark, from: impl Fn(&Fold) -> f32) -> f32 {
        let end = f32::from(open);
        mark.fold.map_or(end, |fold| {
            let part = self.motion.progress(Some(fold.at), FOLD_MS);
            anim::lerp(from(&fold), end, part)
        })
    }

    /// Opens or closes a node, from where it is now.
    pub(super) fn set_open(&mut self, node: &Node, open: bool) {
        if self.is_open(node) == open {
            return;
        }
        let (from, arrow) = (self.folded(node), self.arrow_turned(node));
        self.hold_view(node, Change::Folds);
        // With a filter it is only until the text changes.
        match (self.is_filtering(), open) {
            (true, true) => {
                self.filter_folded.remove(node);
                self.filter_opened.insert(node.clone());
            }
            (true, false) => {
                self.filter_folded.insert(node.clone());
            }
            (false, true) => {
                self.expanded.insert(node.clone());
            }
            (false, false) => {
                self.expanded.remove(node);
            }
        }
        self.fold(node.clone(), from, arrow);
    }

    /// Puts a loaded list below a node with `put`. When the node is open, the
    /// list folds open from the height of what was there.
    pub(super) fn list_arrives(&mut self, node: Node, put: impl FnOnce(&mut Self)) {
        self.hold_view(&node, Change::Arrives);
        let (part, arrow) = (self.folded(&node), self.arrow_turned(&node));
        let before = match part > 0.0 {
            true => self.list_height(&node) * part,
            false => 0.0,
        };
        put(self);
        if before > 0.0 {
            let after = self.list_height(&node);
            let from = if after > before { before / after } else { 1.0 };
            self.fold(node, from, arrow);
        }
    }

    pub(super) fn is_folding(&self) -> bool {
        let running = |fold: &Fold| self.motion.running(Some(fold.at), FOLD_MS);
        self.folds.values().any(running)
    }

    fn fold(&mut self, node: Node, from: f32, arrow: f32) {
        // Those that are done do nothing anymore.
        let motion = self.motion;
        self.folds
            .retain(|_, fold| motion.running(Some(fold.at), FOLD_MS));
        if motion.enabled {
            let at = motion.now;
            self.folds.insert(node, Fold { from, arrow, at });
            self.animate(FOLD_MS + 50);
        }
    }

    /// The node of which the line is brighter: the one that the selected row is
    /// below, or the selected node itself when it is open.
    pub fn lit_level(&self) -> Option<Node> {
        let selected = self.selected.as_ref()?;
        if self.is_open(selected) {
            Some(selected.clone())
        } else {
            parent_of(selected)
        }
    }
}
