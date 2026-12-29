//! A drawing of one row and the rows it is related to by foreign keys, in both
//! directions. [`RowGraph`] decides what is in it, hands out the [`Lookup`]s it
//! wants and takes the answers; [`layout()`] says where everything goes.
//!
//! Everything that was loaded stays in a tree of nodes, whether it is shown or
//! not. After each change `RowGraph::rebuild` derives the blocks and links
//! from it. A row is shown once: the first node with its primary key owns it,
//! and another one that leads to it yields.

mod block;
mod layout;
mod nodes;
#[cfg(test)]
mod tests;
mod view;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use crate::domain::{Cell, ColumnMeta, PeekRow, ReferringRows, RowKey, TableRelations};

pub use block::{
    Block, BlockId, COLUMNS, Content, End, Failure, Field, FieldKind, LineState, Link, ListContent,
    Part, RowContent, Side, Status,
};
pub use layout::{Curve, Layout, Point, Rect, Sizes, layout};

use block::RowData;
use nodes::{Body, Identity, Load, Node, RowNode, Slot, TableKeys, identity, text_key};

/// Lines "Show more" adds to a list.
const LINES: usize = 5;
/// Rows that are kept of a list.
const LIST_ROWS: usize = 50;
/// Relations of a row that are shown at a time.
const RELATIONS: usize = 20;
/// Lookups of one drawing that run at the same time.
const LOOKUPS: usize = 4;
/// The drawing does not grow beyond this.
pub const MAX_BLOCKS: usize = 200;
const TIME_LIMIT: Duration = Duration::from_secs(10);
/// After "Try again".
const RETRY_TIME_LIMIT: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LookupId(u64);

/// Something to ask the database.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lookup {
    pub id: LookupId,
    pub wanted: Wanted,
    pub time_limit: Duration,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Wanted {
    Relations {
        database: String,
        table: String,
    },
    Row {
        database: String,
        table: String,
        key: RowKey,
    },
    Referring {
        database: String,
        table: String,
        key: RowKey,
        limit: usize,
    },
}

#[derive(Clone, Debug)]
pub enum Answer {
    Relations(Result<TableRelations, LookupError>),
    Row(Result<Option<PeekRow>, LookupError>),
    Referring(Result<ReferringRows, LookupError>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LookupError {
    /// The server stopped it at its time limit.
    TimedOut,
    Failed(String),
}

type TableName = (String, String);

/// What a lookup that is out was for.
#[derive(Clone, Debug)]
enum Purpose {
    Table(TableName),
    Node(usize),
}

#[derive(Debug)]
pub struct RowGraph {
    /// The starting row is the first. A node is never removed, so its index
    /// is its [`BlockId`].
    nodes: Vec<Node>,
    tables: HashMap<TableName, TableKeys>,
    /// The row as it was in the grid.
    opened: Arc<RowData>,
    title: String,
    out: HashMap<LookupId, Purpose>,
    next_lookup: u64,
    /// Goes up with each row that gets a block, to tell which was first.
    next_stamp: u64,
    visible: HashSet<usize>,
    owners: HashMap<Identity, BlockId>,
    blocks: Vec<Block>,
    links: Vec<Link>,
}

impl RowGraph {
    /// Starts from a row as the grid shows it.
    pub fn open(
        database: String,
        table: String,
        columns: Vec<ColumnMeta>,
        cells: Vec<Cell>,
    ) -> Self {
        let opened = Arc::new(RowData { columns, cells });
        let start = Node {
            parent: None,
            side: Side::Start,
            database,
            table: table.clone(),
            slot: Slot::new(Load::NeedsKey),
            yielded: false,
            stamp: None,
            body: Body::Row(RowNode {
                row: Some(opened.clone()),
                open: true,
                ..RowNode::default()
            }),
        };
        let mut graph = Self {
            nodes: vec![start],
            tables: HashMap::new(),
            opened,
            title: table,
            out: HashMap::new(),
            next_lookup: 0,
            next_stamp: 0,
            visible: HashSet::new(),
            owners: HashMap::new(),
            blocks: Vec::new(),
            links: Vec::new(),
        };
        graph.rebuild();
        graph
    }

    /// Lookups to start now: never more than 4 are out at once.
    pub fn next_lookups(&mut self) -> Vec<Lookup> {
        let mut lookups = Vec::new();
        let ids: Vec<usize> = self.blocks.iter().map(|b| b.id.0).collect();
        for node in ids {
            if self.needs_table(node) {
                let name = self.nodes[node].table_name();
                let keys = self.tables.entry(name.clone()).or_default();
                if keys.slot.load == Load::Wanted && self.out.len() < LOOKUPS {
                    keys.slot.load = Load::Out;
                    let time_limit = keys.slot.time_limit;
                    let (database, table) = name.clone();
                    let wanted = Wanted::Relations { database, table };
                    lookups.push(self.send(Purpose::Table(name), wanted, time_limit));
                }
            }
            if self.nodes[node].slot.load == Load::Wanted
                && self.out.len() < LOOKUPS
                && let Some(wanted) = self.nodes[node].wanted()
            {
                self.nodes[node].slot.load = Load::Out;
                let time_limit = self.nodes[node].slot.time_limit;
                lookups.push(self.send(Purpose::Node(node), wanted, time_limit));
            }
        }
        lookups
    }

    fn send(&mut self, purpose: Purpose, wanted: Wanted, time_limit: Duration) -> Lookup {
        let id = LookupId(self.next_lookup);
        self.next_lookup += 1;
        self.out.insert(id, purpose);
        Lookup {
            id,
            wanted,
            time_limit,
        }
    }

    /// Takes an answer. One nobody waits for anymore only frees its slot.
    pub fn answer(&mut self, id: LookupId, answer: Answer) {
        match self.out.remove(&id) {
            None => return,
            Some(Purpose::Table(name)) => {
                let waiting = |&n: &usize| self.nodes[n].table_name() == name;
                if !self.visible.iter().any(waiting) {
                    self.tables.remove(&name);
                    return;
                }
                let keys = self.tables.entry(name).or_default();
                match answer {
                    Answer::Relations(Ok(relations)) => {
                        keys.slot.load = Load::Done;
                        keys.relations = Some(Arc::new(relations));
                    }
                    Answer::Relations(Err(e)) => keys.slot.load = Load::Failed(e),
                    Answer::Row(_) | Answer::Referring(_) => keys.slot.load = Load::mixed_up(),
                }
                self.key_of_start();
            }
            Some(Purpose::Node(i)) => {
                let node = &mut self.nodes[i];
                if !self.visible.contains(&i) {
                    node.slot.load = Load::Wanted;
                    return;
                }
                node.answer(answer);
                if i == 0 {
                    self.name_start();
                }
            }
        }
        self.rebuild();
    }

    /// Once the primary key of its table is known, the starting row is fetched
    /// again. Without a key that can be looked up it stays as it was.
    fn key_of_start(&mut self) {
        if self.nodes[0].slot.load != Load::NeedsKey {
            return;
        }
        let Some(relations) = self.relations(0) else {
            return;
        };
        let key = text_key(&self.opened, &relations.primary_key);
        let start = &mut self.nodes[0];
        start.slot.load = if key.is_some() {
            Load::Wanted
        } else {
            Load::Done
        };
        if let Body::Row(row) = &mut start.body {
            row.key = key;
        }
        self.name_start();
    }

    fn name_start(&mut self) {
        let Some(relations) = self.relations(0) else {
            return;
        };
        if let Body::Row(row) = &self.nodes[0].body
            && let Some(data) = &row.row
            && let Some(RowKey(key)) = text_key(data, &relations.primary_key)
        {
            let values: Vec<String> = key.into_iter().map(|(_, value)| value).collect();
            self.title = format!("{} {}", self.nodes[0].table, values.join(", "));
        }
    }

    /// Unfolds the relations of a row, or folds them in with everything beyond.
    pub fn toggle(&mut self, block: BlockId) {
        if self.status_of(block) != Some(Status::Ready) {
            return;
        }
        let full = self.is_full();
        let Body::Row(row) = &mut self.nodes[block.0].body else {
            return;
        };
        if row.open {
            row.open = false;
        } else if !full {
            row.open = true;
            self.contend_again(block.0);
        }
        self.rebuild();
    }

    /// Opens a row of a list as a block with its relations, or takes that block
    /// away. When the row is in the drawing already, returns its block.
    pub fn toggle_line(&mut self, block: BlockId, line: usize) -> Option<BlockId> {
        let shown = self.block(block)?;
        let Content::List(list) = &shown.content else {
            return None;
        };
        let state = *list.lines.get(line)?;
        if state.marked.is_some() {
            return state.marked;
        }
        if state.opened.is_some() {
            if let Body::List(list) = &mut self.nodes[block.0].body
                && let Some(opened) = list.opened.get_mut(&line)
            {
                opened.1 = false;
            }
        } else if !self.is_full() {
            self.open_line(block.0, line);
        }
        self.rebuild();
        None
    }

    fn open_line(&mut self, list_node: usize, line: usize) {
        let next = self.nodes.len();
        let from = &mut self.nodes[list_node];
        let (side, database, table) = (from.side, from.database.clone(), from.table.clone());
        let Body::List(list) = &mut from.body else {
            return;
        };
        if let Some((node, open)) = list.opened.get_mut(&line) {
            *open = true;
            let node = *node;
            if let Body::Row(row) = &mut self.nodes[node].body {
                row.open = true;
            }
            self.nodes[node].yielded = false;
            self.contend_again(node);
            return;
        }
        let Some(rows) = &list.rows else { return };
        let row = RowData {
            columns: rows.columns.clone(),
            cells: rows.rows[line].clone(),
        };
        list.opened.insert(line, (next, true));
        self.nodes.push(Node {
            parent: Some(list_node),
            side,
            database,
            table,
            slot: Slot::new(Load::Done),
            yielded: false,
            stamp: None,
            body: Body::Row(RowNode {
                row: Some(Arc::new(row)),
                open: true,
                ..RowNode::default()
            }),
        });
    }

    /// What comes back into the drawing gets its own block again, unless its
    /// row is somewhere else by now.
    fn contend_again(&mut self, node: usize) {
        for child in self.nodes[node].children() {
            self.nodes[child].yielded = false;
            self.contend_again(child);
        }
    }

    pub fn show_more(&mut self, block: BlockId) {
        let shown = self.block(block);
        if shown.is_some_and(|b| b.parts().contains(&Part::ShowMore))
            && let Body::List(list) = &mut self.nodes[block.0].body
        {
            list.shown += LINES;
            self.rebuild();
        }
    }

    pub fn show_columns(&mut self, block: BlockId, all: bool) {
        if let Some(Body::Row(row)) = self.nodes.get_mut(block.0).map(|n| &mut n.body) {
            row.all = all;
            self.rebuild();
        }
    }

    pub fn more_relations(&mut self, block: BlockId) {
        let Some(Content::Row(shown)) = self.block(block).map(|b| &b.content) else {
            return;
        };
        if shown.more_relations == 0 || self.is_full() {
            return;
        }
        if let Body::Row(row) = &mut self.nodes[block.0].body {
            row.relations_shown += RELATIONS;
        }
        self.rebuild();
    }

    /// Asks again for what failed in a block, with more time.
    pub fn retry(&mut self, block: BlockId) {
        if !matches!(self.status_of(block), Some(Status::Failed(_))) {
            return;
        }
        self.nodes[block.0].slot.retry();
        let name = self.nodes[block.0].table_name();
        if let Some(keys) = self.tables.get_mut(&name) {
            keys.slot.retry();
        }
        self.rebuild();
    }

    /// The blocks to draw, the starting block first.
    pub fn blocks(&self) -> &[Block] {
        &self.blocks
    }

    pub fn block(&self, id: BlockId) -> Option<&Block> {
        self.blocks.iter().find(|b| b.id == id)
    }

    fn status_of(&self, id: BlockId) -> Option<Status> {
        self.block(id).map(|b| b.status.clone())
    }

    /// The lines between the blocks.
    pub fn links(&self) -> &[Link] {
        &self.links
    }

    /// `orders 1044`, `order_line 7, 2`, or `log` without a primary key. The
    /// key is there once the keys of the table are.
    pub fn title(&self) -> &str {
        &self.title
    }

    /// The drawing has reached [`MAX_BLOCKS`] and does not grow.
    pub fn is_full(&self) -> bool {
        self.blocks.len() >= MAX_BLOCKS
    }

    /// Whether it was opened from this row of the grid.
    pub fn starts_with(
        &self,
        database: &str,
        table: &str,
        columns: &[ColumnMeta],
        cells: &[Cell],
    ) -> bool {
        let start = &self.nodes[0];
        if start.database != database || start.table != table {
            return false;
        }
        let row = RowData {
            columns: columns.to_vec(),
            cells: cells.to_vec(),
        };
        let key = |row| {
            let relations = self.relations(0)?;
            identity(&start.database, &start.table, row, &relations.primary_key)
        };
        match (key(&self.opened), key(&row)) {
            (Some(ours), Some(other)) => ours == other,
            _ => self.opened.same_cells(&row),
        }
    }

    fn relations(&self, node: usize) -> Option<Arc<TableRelations>> {
        let keys = self.tables.get(&self.nodes[node].table_name())?;
        keys.relations.clone()
    }
}
