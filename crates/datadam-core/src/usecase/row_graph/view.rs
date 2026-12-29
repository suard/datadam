//! Makes the blocks and lines to draw from the nodes that have a block.

use crate::domain::ForeignKey;

use super::nodes::{ListNode, key_name, position};
use super::*;

impl RowGraph {
    fn label(&self, i: usize) -> String {
        let node = &self.nodes[i];
        if node.database == self.nodes[0].database || node.database.is_empty() {
            node.table.clone()
        } else {
            format!("{}.{}", node.database, node.table)
        }
    }

    pub(super) fn view(&self, i: usize) -> Block {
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
    pub(super) fn make_links(&self) -> Vec<Link> {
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
