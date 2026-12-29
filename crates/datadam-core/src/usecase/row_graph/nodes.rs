//! The tree behind the drawing, and how blocks and links come from it.

use std::cmp::Reverse;
use std::collections::BinaryHeap;

use crate::domain::ForeignKey;

use super::*;

/// How far a lookup is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Load {
    /// Only for the starting row: the primary key of its table comes first.
    NeedsKey,
    Wanted,
    Out,
    Done,
    Failed(LookupError),
}

impl Load {
    pub fn mixed_up() -> Self {
        Load::Failed(LookupError::Failed(
            "The answer was for something else".into(),
        ))
    }
}

#[derive(Debug)]
pub(super) struct Slot {
    pub load: Load,
    pub time_limit: Duration,
}

impl Slot {
    pub fn new(load: Load) -> Self {
        Self {
            load,
            time_limit: TIME_LIMIT,
        }
    }

    pub fn retry(&mut self) {
        if matches!(self.load, Load::Failed(_)) {
            self.load = Load::Wanted;
            self.time_limit = RETRY_TIME_LIMIT;
        }
    }
}

/// The keys of a table, shared by all its blocks.
#[derive(Debug)]
pub(super) struct TableKeys {
    pub slot: Slot,
    pub relations: Option<Arc<TableRelations>>,
}

impl Default for TableKeys {
    fn default() -> Self {
        Self {
            slot: Slot::new(Load::Wanted),
            relations: None,
        }
    }
}

#[derive(Debug)]
pub(super) struct Node {
    pub parent: Option<usize>,
    pub side: Side,
    pub database: String,
    pub table: String,
    pub slot: Slot,
    /// Its row has a block elsewhere, or had one when it was last shown.
    pub yielded: bool,
    /// When it got the block of its row.
    pub stamp: Option<u64>,
    pub body: Body,
}

#[derive(Debug)]
pub(super) enum Body {
    Row(RowNode),
    List(ListNode),
    Empty,
}

#[derive(Debug)]
pub(super) struct RowNode {
    /// The key it is looked up by.
    pub key: Option<RowKey>,
    /// Why it can not be looked up.
    pub obstacle: Option<Status>,
    /// `None` when the lookup is not done, or found nothing.
    pub row: Option<Arc<RowData>>,
    /// Shows all columns.
    pub all: bool,
    pub open: bool,
    pub relations_shown: usize,
    /// Made when it is opened for the first time.
    pub children: Option<Children>,
}

impl Default for RowNode {
    fn default() -> Self {
        Self {
            key: None,
            obstacle: None,
            row: None,
            all: false,
            open: false,
            relations_shown: RELATIONS,
            children: None,
        }
    }
}

#[derive(Debug)]
pub(super) struct Children {
    pub relations: Vec<Relation>,
    /// The block that names the tables without rows.
    pub empty: usize,
}

#[derive(Debug)]
pub(super) struct Relation {
    pub key: ForeignKey,
    pub node: usize,
}

#[derive(Debug)]
pub(super) struct ListNode {
    pub fk: ForeignKey,
    pub key: Option<RowKey>,
    pub obstacle: Option<Status>,
    pub rows: Option<Arc<ReferringRows>>,
    pub shown: usize,
    /// The node of each line that was ever opened, and whether it is now.
    pub opened: BTreeMap<usize, (usize, bool)>,
}

/// A row, by its table and the values of its primary key as they were fetched.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct Identity {
    database: String,
    table: String,
    key: Vec<String>,
}

pub(super) fn identity(
    database: &str,
    table: &str,
    row: &RowData,
    primary_key: &[String],
) -> Option<Identity> {
    identity_of(database, table, &row.columns, &row.cells, primary_key)
}

fn identity_of(
    database: &str,
    table: &str,
    columns: &[ColumnMeta],
    cells: &[Cell],
    primary_key: &[String],
) -> Option<Identity> {
    if primary_key.is_empty() {
        return None;
    }
    let value = |name: &String| match cells.get(position(columns, name)?)? {
        Cell::Text(v) => Some(v.clone()),
        // Only the start of a longer value is there.
        Cell::Binary { preview, .. } if preview.ends_with('…') => None,
        Cell::Binary { preview, .. } => Some(preview.clone()),
        Cell::Null => None,
    };
    Some(Identity {
        database: database.into(),
        table: table.into(),
        key: primary_key.iter().map(value).collect::<Option<_>>()?,
    })
}

/// The primary key of a row to look it up by, if every value is text.
pub(super) fn text_key(row: &RowData, primary_key: &[String]) -> Option<RowKey> {
    if primary_key.is_empty() {
        return None;
    }
    match lookup_key(row, primary_key, primary_key) {
        KeyValue::Key(key) => Some(key),
        KeyValue::Null | KeyValue::Obstacle(_) => None,
    }
}

/// MySQL may write a column in a foreign key in another case than in its table.
fn position(columns: &[ColumnMeta], name: &str) -> Option<usize> {
    let same = |c: &ColumnMeta| c.name == name;
    let similar = |c: &ColumnMeta| c.name.eq_ignore_ascii_case(name);
    let exact = columns.iter().position(same);
    exact.or_else(|| columns.iter().position(similar))
}

enum KeyValue {
    Key(RowKey),
    /// A part is NULL, so it refers to nothing.
    Null,
    Obstacle(Status),
}

/// The values of `columns` in `row`, as a key on the columns `names`.
fn lookup_key(row: &RowData, columns: &[String], names: &[String]) -> KeyValue {
    let mut key = Vec::new();
    let mut obstacle = None;
    for (column, name) in columns.iter().zip(names) {
        let cell = position(&row.columns, column).and_then(|i| row.cells.get(i));
        match cell {
            Some(Cell::Null) => return KeyValue::Null,
            Some(Cell::Text(v)) => key.push((name.clone(), v.clone())),
            Some(Cell::Binary { .. }) => obstacle = Some(Status::BinaryKey),
            None => obstacle = Some(Status::NoColumn(column.clone())),
        }
    }
    match obstacle {
        Some(status) => KeyValue::Obstacle(status),
        None => KeyValue::Key(RowKey(key)),
    }
}

impl RowData {
    pub fn same_cells(&self, other: &Self) -> bool {
        let same = |(a, b): (&Cell, &Cell)| match (a, b) {
            (Cell::Null, Cell::Null) => true,
            (Cell::Text(a), Cell::Text(b)) => a == b,
            (
                Cell::Binary { len, preview },
                Cell::Binary {
                    len: other_len,
                    preview: other,
                },
            ) => len == other_len && preview == other,
            _ => false,
        };
        self.cells.len() == other.cells.len() && self.cells.iter().zip(&other.cells).all(same)
    }
}

impl Node {
    pub fn table_name(&self) -> TableName {
        (self.database.clone(), self.table.clone())
    }

    /// The nodes that hang from it, shown or not.
    pub fn children(&self) -> Vec<usize> {
        match &self.body {
            Body::Row(row) => {
                let children = row.children.iter().flat_map(|c| &c.relations);
                children.map(|r| r.node).collect()
            }
            Body::List(list) => list.opened.values().map(|(node, _)| *node).collect(),
            Body::Empty => Vec::new(),
        }
    }

    pub fn wanted(&self) -> Option<Wanted> {
        let (database, table) = self.table_name();
        match &self.body {
            Body::Row(row) => Some(Wanted::Row {
                database,
                table,
                key: row.key.clone()?,
            }),
            Body::List(list) => Some(Wanted::Referring {
                database,
                table,
                key: list.key.clone()?,
                limit: LIST_ROWS,
            }),
            Body::Empty => None,
        }
    }

    pub fn answer(&mut self, answer: Answer) {
        self.slot.load = match (&mut self.body, answer) {
            (Body::Row(row), Answer::Row(Ok(found))) => {
                row.row = found.map(|(columns, cells)| Arc::new(RowData { columns, cells }));
                Load::Done
            }
            (Body::List(list), Answer::Referring(Ok(mut rows))) => {
                if rows.rows.len() > LIST_ROWS {
                    rows.rows.truncate(LIST_ROWS);
                    rows.truncated = true;
                }
                list.rows = Some(Arc::new(rows));
                Load::Done
            }
            (_, Answer::Row(Err(e)) | Answer::Referring(Err(e)) | Answer::Relations(Err(e))) => {
                Load::Failed(e)
            }
            _ => Load::mixed_up(),
        };
    }

    /// A list that has no rows. Those are named together in one block.
    fn is_empty_list(&self) -> bool {
        match &self.body {
            Body::List(list) => list.rows.as_ref().is_some_and(|r| r.rows.is_empty()),
            Body::Row(_) | Body::Empty => false,
        }
    }
}

impl RowGraph {
    /// A block is only complete with the keys of its table: they say which
    /// columns come first and which row it is.
    pub(super) fn needs_table(&self, node: usize) -> bool {
        let node = &self.nodes[node];
        match &node.body {
            Body::Row(row) => {
                row.obstacle.is_none() && (row.row.is_some() || node.slot.load != Load::Done)
            }
            Body::List(list) => list.rows.as_ref().is_some_and(|r| !r.rows.is_empty()),
            Body::Empty => false,
        }
    }

    fn status(&self, i: usize) -> Status {
        let node = &self.nodes[i];
        let failed = |slot: &Slot, of_list| match &slot.load {
            Load::Failed(error) => Some(Status::Failed(Failure {
                error: error.clone(),
                time_limit: slot.time_limit,
                of_list,
            })),
            _ => None,
        };
        let (obstacle, is_list) = match &node.body {
            Body::Row(row) => (&row.obstacle, false),
            Body::List(list) => (&list.obstacle, true),
            Body::Empty => return Status::Ready,
        };
        if let Some(obstacle) = obstacle {
            return obstacle.clone();
        }
        if let Some(failed) = failed(&node.slot, is_list) {
            return failed;
        }
        if node.slot.load == Load::Done
            && let Body::Row(RowNode {
                row: None,
                key: Some(key),
                ..
            }) = &node.body
        {
            return Status::Missing(key.clone());
        }
        let keys = self.tables.get(&node.table_name());
        let keys = keys.filter(|_| self.needs_table(i));
        if let Some(failed) = keys.and_then(|k| failed(&k.slot, false)) {
            return failed;
        }
        if node.slot.load == Load::Done && keys.is_some_and(|k| k.relations.is_some()) {
            Status::Ready
        } else {
            Status::Loading
        }
    }

    fn identity_of_node(&self, i: usize) -> Option<Identity> {
        let node = &self.nodes[i];
        let Body::Row(RowNode { row: Some(row), .. }) = &node.body else {
            return None;
        };
        if node.slot.load != Load::Done {
            return None;
        }
        let relations = self.relations(i)?;
        identity(&node.database, &node.table, row, &relations.primary_key)
    }

    fn identity_of_line(&self, i: usize, line: usize) -> Option<Identity> {
        let node = &self.nodes[i];
        let Body::List(list) = &node.body else {
            return None;
        };
        let (rows, relations) = (list.rows.as_ref()?, self.relations(i)?);
        let cells = rows.rows.get(line)?;
        let key = &relations.primary_key;
        identity_of(&node.database, &node.table, &rows.columns, cells, key)
    }

    /// Decides again which nodes have a block, and makes the blocks and links.
    ///
    /// What was there goes first, so it stays. Then what comes back, in the
    /// order in which the rows first got their blocks, then what is new.
    pub(super) fn rebuild(&mut self) {
        let before = std::mem::take(&mut self.visible);
        self.owners.clear();
        let mut queue = BinaryHeap::new();
        let mut order = 0;
        let mut waiting = vec![0];
        while self.visible.len() < MAX_BLOCKS {
            for i in waiting.drain(..) {
                let node = &self.nodes[i];
                let first = match (node.stamp, self.identity_of_node(i)) {
                    (Some(stamp), Some(_)) => stamp,
                    (None, Some(_)) => u64::MAX,
                    // Nothing to compete for, and there may be more behind it.
                    (_, None) => 0,
                };
                queue.push(Reverse((!before.contains(&i), first, order, i)));
                order += 1;
            }
            let Some(Reverse((.., i))) = queue.pop() else {
                break;
            };
            if self.nodes[i].yielded || self.nodes[i].is_empty_list() {
                continue;
            }
            if let Some(identity) = self.identity_of_node(i) {
                if self.owners.contains_key(&identity) {
                    self.nodes[i].yielded = true;
                    self.nodes[i].stamp = None;
                    continue;
                }
                self.owners.insert(identity, BlockId(i));
                if self.nodes[i].stamp.is_none() {
                    self.nodes[i].stamp = Some(self.next_stamp);
                    self.next_stamp += 1;
                }
            }
            self.visible.insert(i);
            self.make_children(i);
            waiting = self.shown_children(i);
        }
        self.blocks = self
            .tree_order()
            .into_iter()
            .map(|i| self.view(i))
            .collect();
        self.links = self.make_links();
    }

    /// The nodes that would have a block if their rows had none elsewhere.
    fn shown_children(&self, i: usize) -> Vec<usize> {
        match &self.nodes[i].body {
            Body::Row(row) if row.open && self.status(i) == Status::Ready => {
                let Some(children) = &row.children else {
                    return Vec::new();
                };
                let shown = children.relations.iter().take(row.relations_shown);
                let mut nodes: Vec<usize> = shown.map(|r| r.node).collect();
                if nodes.iter().any(|&n| self.nodes[n].is_empty_list()) {
                    nodes.push(children.empty);
                }
                nodes
            }
            Body::List(list) => {
                let open = list.opened.values().filter(|(_, open)| *open);
                open.map(|(node, _)| *node).collect()
            }
            Body::Row(_) | Body::Empty => Vec::new(),
        }
    }

    fn tree_order(&self) -> Vec<usize> {
        let mut order = Vec::new();
        let mut stack = vec![0];
        while let Some(i) = stack.pop() {
            if self.visible.contains(&i) {
                order.push(i);
                stack.extend(self.shown_children(i).into_iter().rev());
            }
        }
        order
    }

    /// The foreign key by which a row was opened from a list, with the row the
    /// list belongs to.
    fn came_by(&self, i: usize) -> Option<(&ForeignKey, usize)> {
        let parent = self.nodes[i].parent?;
        match &self.nodes[parent].body {
            Body::List(list) => Some((&list.fk, self.nodes[parent].parent?)),
            Body::Row(_) | Body::Empty => None,
        }
    }

    fn make_children(&mut self, i: usize) {
        let Body::Row(row) = &self.nodes[i].body else {
            return;
        };
        if !row.open || row.children.is_some() || self.status(i) != Status::Ready {
            return;
        }
        let (Some(data), Some(relations)) = (row.row.clone(), self.relations(i)) else {
            return;
        };
        let start = self.nodes[i].side == Side::Start;
        let side = self.nodes[i].side;
        let side_of = |outgoing: bool| match (start, outgoing) {
            (true, true) => Side::Left,
            (true, false) => Side::Right,
            (false, _) => side,
        };
        let new = |outgoing, database: &str, table: &str, load, body| Node {
            parent: Some(i),
            side: side_of(outgoing),
            database: database.into(),
            table: table.into(),
            slot: Slot::new(load),
            yielded: false,
            stamp: None,
            body,
        };

        let mut made = Vec::new();
        let came_by = self.came_by(i).map(|(key, _)| key);
        let mut outgoing: Vec<&ForeignKey> = relations.outgoing.iter().collect();
        outgoing.sort_by_key(|k| (&k.ref_table, &k.ref_database, &k.name));
        for key in outgoing {
            // The row it refers to is where it was opened from.
            if came_by.is_some_and(|by| key_name(by) == key_name(key)) {
                continue;
            }
            let mut row = RowNode::default();
            let load = match lookup_key(&data, &key.columns, &key.ref_columns) {
                KeyValue::Null => continue,
                KeyValue::Key(found) => {
                    row.key = Some(found);
                    Load::Wanted
                }
                KeyValue::Obstacle(status) => {
                    row.obstacle = Some(status);
                    Load::Done
                }
            };
            let body = Body::Row(row);
            let node = new(true, &key.ref_database, &key.ref_table, load, body);
            made.push((key, node));
        }
        let mut incoming: Vec<_> = relations.incoming.iter().collect();
        incoming.sort_by_key(|k| (&k.key.table, &k.database, &k.key.name));
        for from in incoming {
            let key = &from.key;
            let mut list = ListNode {
                fk: key.clone(),
                key: None,
                obstacle: None,
                rows: None,
                shown: LINES,
                opened: BTreeMap::new(),
            };
            let mut load = Load::Done;
            match lookup_key(&data, &key.ref_columns, &key.columns) {
                // Nothing can refer to NULL.
                KeyValue::Null => list.rows = Some(Arc::default()),
                KeyValue::Key(found) => {
                    list.key = Some(found);
                    load = Load::Wanted;
                }
                KeyValue::Obstacle(status) => list.obstacle = Some(status),
            }
            let node = new(false, &from.database, &key.table, load, Body::List(list));
            made.push((key, node));
        }

        let mut children = Children {
            relations: Vec::new(),
            empty: self.nodes.len(),
        };
        let mut nodes = vec![new(false, "", "", Load::Done, Body::Empty)];
        for (key, node) in made {
            children.relations.push(Relation {
                key: key.clone(),
                node: children.empty + nodes.len(),
            });
            nodes.push(node);
        }
        self.nodes.extend(nodes);
        if let Body::Row(row) = &mut self.nodes[i].body {
            row.children = Some(children);
        }
    }

    fn label(&self, i: usize) -> String {
        let node = &self.nodes[i];
        if node.database == self.nodes[0].database || node.database.is_empty() {
            node.table.clone()
        } else {
            format!("{}.{}", node.database, node.table)
        }
    }

    fn view(&self, i: usize) -> Block {
        let node = &self.nodes[i];
        let status = self.status(i);
        let content = match &node.body {
            Body::Row(row) => Content::Row(self.row_view(i, row, &status)),
            Body::List(list) => Content::List(self.list_view(i, list, &status)),
            Body::Empty => Content::Empty(self.empty_tables(node.parent)),
        };
        Block {
            id: BlockId(i),
            side: node.side,
            parent: node.parent.map(BlockId),
            database: node.database.clone(),
            table: node.table.clone(),
            label: self.label(i),
            status,
            content,
        }
    }

    fn row_view(&self, i: usize, row: &RowNode, status: &Status) -> RowContent {
        // The columns would change places when the keys arrive. Only the
        // starting row was on the screen already.
        let hidden = *status == Status::Loading && i != 0;
        let data = row.row.clone().filter(|_| !hidden);
        let relations = self.relations(i).unwrap_or_default();
        let open = row.open && *status == Status::Ready;
        let children = row.children.as_ref().map_or(0, |c| c.relations.len());
        let left = children.saturating_sub(row.relations_shown);
        let key = data
            .as_ref()
            .and_then(|data| text_key(data, &relations.primary_key));
        RowContent {
            fields: data
                .as_ref()
                .map_or_else(Vec::new, |data| field_order(&data.columns, &relations)),
            all: row.all,
            open,
            more_relations: if open { left.min(RELATIONS) } else { 0 },
            no_keys: open && relations.outgoing.is_empty() && relations.incoming.is_empty(),
            key: key.or_else(|| row.key.clone()),
            row: data,
        }
    }

    fn list_view(&self, i: usize, list: &ListNode, status: &Status) -> ListContent {
        let rows = list.rows.as_ref();
        let ready = rows.filter(|_| *status == Status::Ready);
        let relations = self.relations(i).unwrap_or_default();
        let lines = ready.map_or(0, |r| r.rows.len().min(list.shown));
        ListContent {
            key_columns: list.fk.columns.clone(),
            rows: rows.cloned(),
            order: ready.map_or_else(Vec::new, |r| line_order(&r.columns, &relations, &list.fk)),
            lines: (0..lines)
                .map(|line| self.line_view(i, list, line))
                .collect(),
            key: list.key.clone(),
        }
    }

    fn line_view(&self, i: usize, list: &ListNode, line: usize) -> LineState {
        let own = list.opened.get(&line);
        if let Some((node, _)) = own.filter(|(node, _)| self.visible.contains(node)) {
            return LineState {
                opened: Some(BlockId(*node)),
                marked: None,
            };
        }
        let identity = self.identity_of_line(i, line);
        LineState {
            opened: None,
            marked: identity.and_then(|id| self.owners.get(&id)).copied(),
        }
    }

    /// The names of the tables without rows. When another foreign key of the
    /// same table does have rows, with the columns of the one that has none.
    fn empty_tables(&self, parent: Option<usize>) -> Vec<String> {
        let Some(Body::Row(row)) = parent.map(|p| &self.nodes[p].body) else {
            return Vec::new();
        };
        let Some(children) = &row.children else {
            return Vec::new();
        };
        let shown = || children.relations.iter().take(row.relations_shown);
        let mut names = Vec::new();
        for relation in shown().filter(|r| self.nodes[r.node].is_empty_list()) {
            let table = self.nodes[relation.node].table_name();
            let another = shown().any(|r| {
                let node = &self.nodes[r.node];
                matches!(node.body, Body::List(_))
                    && node.table_name() == table
                    && !node.is_empty_list()
            });
            let mut name = self.label(relation.node);
            if another {
                name = format!("{name} ({})", relation.key.columns.join(", "));
            }
            if !names.contains(&name) {
                names.push(name);
            }
        }
        names
    }

    /// First the lines the drawing grew by, then those to rows that were there
    /// already. One foreign key between two rows is one line.
    fn make_links(&self) -> Vec<Link> {
        let mut links = Vec::new();
        let mut drawn = HashSet::new();
        for block in &self.blocks {
            let Some(parent) = block.parent else { continue };
            let from = End::block(block.id);
            let mut to = End::block(parent);
            match (&self.nodes[parent.0].body, &self.nodes[block.id.0].body) {
                (Body::Row(row), Body::Row(_)) => {
                    let relations = row.children.iter().flat_map(|c| &c.relations);
                    for relation in relations.filter(|r| r.node == block.id.0) {
                        drawn.insert((parent, key_name(&relation.key), block.id));
                        links.push(Link {
                            from: to,
                            to: from,
                            columns: relation.key.columns.clone(),
                        });
                    }
                    continue;
                }
                (Body::List(list), Body::Row(_)) => {
                    let line = list.opened.iter().find(|(_, (n, _))| *n == block.id.0);
                    to.line = line.map(|(line, _)| *line);
                    if let Some(row) = self.nodes[parent.0].parent {
                        drawn.insert((block.id, key_name(&list.fk), BlockId(row)));
                    }
                }
                _ => {}
            }
            let columns = match &self.nodes[block.id.0].body {
                Body::List(list) => list.fk.columns.clone(),
                Body::Row(_) | Body::Empty => Vec::new(),
            };
            links.push(Link { from, to, columns });
        }
        for block in &self.blocks {
            let Body::Row(row) = &self.nodes[block.id.0].body else {
                continue;
            };
            let Some(children) = row.children.as_ref().filter(|_| row.open) else {
                continue;
            };
            for relation in children.relations.iter().take(row.relations_shown) {
                if !self.nodes[relation.node].yielded {
                    continue;
                }
                let identity = self.identity_of_node(relation.node);
                let Some(&owner) = identity.and_then(|id| self.owners.get(&id)) else {
                    continue;
                };
                if drawn.insert((block.id, key_name(&relation.key), owner)) {
                    links.push(Link {
                        from: End::block(block.id),
                        to: End::block(owner),
                        columns: relation.key.columns.clone(),
                    });
                }
            }
        }
        for block in &self.blocks {
            let (Content::List(content), Some(parent)) = (&block.content, block.parent) else {
                continue;
            };
            let Body::List(list) = &self.nodes[block.id.0].body else {
                continue;
            };
            for (line, state) in content.lines.iter().enumerate() {
                if let Some(row) = state.marked
                    && drawn.insert((row, key_name(&list.fk), parent))
                {
                    links.push(Link {
                        from: End::block(row),
                        to: End {
                            block: block.id,
                            line: Some(line),
                        },
                        columns: Vec::new(),
                    });
                }
            }
        }
        links
    }
}

/// Tells the foreign keys of one table apart, from whichever side they come.
fn key_name(key: &ForeignKey) -> (&str, &[String]) {
    (&key.name, &key.columns)
}

/// Primary key first, then the columns of foreign keys, then the others.
fn field_order(columns: &[ColumnMeta], relations: &TableRelations) -> Vec<(usize, FieldKind)> {
    let mut order: Vec<(usize, FieldKind)> = Vec::new();
    let mut add = |i: usize, kind| {
        if !order.iter().any(|(seen, _)| *seen == i) {
            order.push((i, kind));
        }
    };
    for name in &relations.primary_key {
        if let Some(i) = position(columns, name) {
            add(i, FieldKind::PrimaryKey);
        }
    }
    let of_keys = relations.outgoing.iter().flat_map(|k| &k.columns);
    let mut foreign: Vec<usize> = of_keys.filter_map(|n| position(columns, n)).collect();
    foreign.sort_unstable();
    for i in foreign {
        add(i, FieldKind::ForeignKey);
    }
    for i in 0..columns.len() {
        add(i, FieldKind::Plain);
    }
    order
}

fn line_order(columns: &[ColumnMeta], relations: &TableRelations, by: &ForeignKey) -> Vec<usize> {
    let led_here: Vec<usize> = by
        .columns
        .iter()
        .filter_map(|n| position(columns, n))
        .collect();
    let mut order: Vec<usize> = relations
        .primary_key
        .iter()
        .filter_map(|n| position(columns, n))
        .collect();
    for i in 0..columns.len() {
        if !order.contains(&i) {
            order.push(i);
        }
    }
    // A table with nothing else still has something to show.
    if order.iter().any(|i| !led_here.contains(i)) {
        order.retain(|i| !led_here.contains(i));
    }
    order
}
