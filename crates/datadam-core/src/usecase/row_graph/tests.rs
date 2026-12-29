//! A small shop as the database: the tests answer lookups from it.

use super::*;
use crate::domain::{ForeignKey, IncomingKey};

mod growing;
mod loading;
mod placing;
mod showing;

/// Declared as `(table, columns, referred table, referred columns)`.
type Key = (&'static str, &'static str, &'static str, &'static str);

/// Tables with their primary key, columns and rows; and their foreign keys.
/// Lists of columns and values are separated by spaces. `~` is NULL, and a
/// value that starts with `0x` is binary.
#[derive(Clone, Default)]
struct Shop {
    tables: Vec<(&'static str, &'static str, &'static str, Vec<String>)>,
    keys: Vec<Key>,
    /// The values that compare as equal, as in a case-insensitive collation.
    ignore_case: bool,
}

fn words(list: &str) -> Vec<String> {
    list.split_whitespace().map(Into::into).collect()
}

fn cell(value: &str) -> Cell {
    match value {
        "~" => Cell::Null,
        v if v.starts_with("0x") => Cell::Binary {
            len: 16,
            preview: v.into(),
        },
        v => Cell::Text(v.into()),
    }
}

fn columns(names: &str) -> Vec<ColumnMeta> {
    let column = |name| ColumnMeta {
        name,
        type_name: "INT".into(),
        origin: None,
    };
    words(names).into_iter().map(column).collect()
}

/// `shop`, unless the name says another: `stock.item`.
fn split(name: &str) -> (String, String) {
    let (database, table) = name.split_once('.').unwrap_or(("shop", name));
    (database.into(), table.into())
}

fn foreign_key(&(table, own, to, referred): &Key) -> ForeignKey {
    let (ref_database, ref_table) = split(to);
    ForeignKey {
        name: format!("fk_{own}"),
        table: split(table).1,
        columns: words(own),
        ref_database,
        ref_table,
        ref_columns: words(referred),
    }
}

impl Shop {
    fn table(
        mut self,
        name: &'static str,
        primary: &'static str,
        columns: &'static str,
        rows: &[&str],
    ) -> Self {
        let rows = rows.iter().map(|r| r.to_string()).collect();
        self.tables.push((name, primary, columns, rows));
        self
    }

    fn key(
        mut self,
        table: &'static str,
        columns: &'static str,
        to: &'static str,
        referred: &'static str,
    ) -> Self {
        self.keys.push((table, columns, to, referred));
        self
    }

    /// Orders 1044 and 1045 of customer 222, with lines and a refund table
    /// that is empty.
    fn usual() -> Self {
        Self::default()
            .table("customer", "id", "id name", &["222 Ann", "223 Bob"])
            .table(
                "orders",
                "id",
                "id customer_id status",
                &["1044 222 paid", "1045 222 open", "1046 223 open"],
            )
            .table(
                "order_line",
                "order_id line",
                "order_id line amount",
                &["1044 1 10", "1044 2 20", "1045 1 30"],
            )
            .table("refund", "id", "id order_id", &[])
            .key("orders", "customer_id", "customer", "id")
            .key("order_line", "order_id", "orders", "id")
            .key("refund", "order_id", "orders", "id")
    }

    fn find(&self, database: &str, table: &str) -> &(&str, &str, &str, Vec<String>) {
        let named = |t: &&(&str, &str, &str, Vec<String>)| {
            split(t.0) == (database.to_string(), table.to_string())
        };
        self.tables.iter().find(named).expect("a known table")
    }

    fn with_key(&self, database: &str, table: &str, key: &RowKey) -> Vec<Vec<Cell>> {
        let (_, _, names, rows) = self.find(database, table);
        let names = words(names);
        let same = |value: &str, wanted: &str| {
            value == wanted || self.ignore_case && value.eq_ignore_ascii_case(wanted)
        };
        let matches = |row: &Vec<String>| {
            key.0.iter().all(|(column, wanted)| {
                let i = names.iter().position(|n| n == column).expect("a column");
                same(&row[i], wanted)
            })
        };
        let rows = rows.iter().map(|r| words(r)).filter(matches);
        rows.map(|r| r.iter().map(|v| cell(v)).collect()).collect()
    }

    fn answer(&self, wanted: &Wanted) -> Answer {
        match wanted {
            Wanted::Relations { database, table } => {
                let own = |name: &str| split(name) == (database.clone(), table.clone());
                Answer::Relations(Ok(TableRelations {
                    primary_key: words(self.find(database, table).1),
                    outgoing: self
                        .keys
                        .iter()
                        .filter(|k| own(k.0))
                        .map(foreign_key)
                        .collect(),
                    incoming: self
                        .keys
                        .iter()
                        .filter(|k| own(k.2))
                        .map(|k| IncomingKey {
                            database: split(k.0).0,
                            key: foreign_key(k),
                        })
                        .collect(),
                }))
            }
            Wanted::Row {
                database,
                table,
                key,
            } => {
                let row = self.with_key(database, table, key).into_iter().next();
                let names = self.find(database, table).2;
                Answer::Row(Ok(row.map(|cells| (columns(names), cells))))
            }
            Wanted::Referring {
                database,
                table,
                key,
                limit,
            } => {
                let mut rows = self.with_key(database, table, key);
                let truncated = rows.len() > *limit;
                rows.truncate(*limit);
                Answer::Referring(Ok(ReferringRows {
                    columns: columns(self.find(database, table).2),
                    rows,
                    truncated,
                }))
            }
        }
    }

    fn open_only(&self, table: &str, row: &str) -> RowGraph {
        let (database, name) = split(table);
        let names = self.find(&database, &name).2;
        let cells = words(row).iter().map(|v| cell(v)).collect();
        RowGraph::open(database, name, columns(names), cells)
    }

    /// Opens a row and answers everything it asks.
    fn open(&self, table: &str, row: &str) -> RowGraph {
        let mut graph = self.open_only(table, row);
        self.settle(&mut graph);
        graph
    }

    fn settle(&self, graph: &mut RowGraph) {
        loop {
            let lookups = graph.next_lookups();
            if lookups.is_empty() {
                break;
            }
            for lookup in lookups {
                graph.answer(lookup.id, self.answer(&lookup.wanted));
            }
        }
    }
}

/// What a block says it is: `orders 1044`, `[orders]` for a list and
/// `(No rows in: refund)`.
fn name(graph: &RowGraph, id: BlockId) -> String {
    let block = graph.block(id).expect("a block that is there");
    match &block.content {
        Content::Row(row) => {
            let of_key = |f: &Field<'_>| f.kind == FieldKind::PrimaryKey;
            let fields = (0..row.columns()).filter_map(|i| row.field(i));
            let key: Vec<String> = fields
                .filter(of_key)
                .map(|f| f.cell.to_clipboard())
                .collect();
            format!("{} {}", block.label, key.join(" "))
        }
        Content::List(_) => format!("[{}]", block.label),
        Content::Empty(_) => format!("({})", block.message().unwrap()),
    }
}

fn names(graph: &RowGraph) -> Vec<String> {
    graph.blocks().iter().map(|b| name(graph, b.id)).collect()
}

/// `orders 1044 -customer_id> customer 222`, and `orders 1045 - [orders]:1`
/// for a line of a list.
fn lines(graph: &RowGraph) -> Vec<String> {
    let end = |end: End| match end.line {
        Some(line) => format!("{}:{line}", name(graph, end.block)),
        None => name(graph, end.block),
    };
    let link = |l: &Link| {
        let arrow = match l.columns.join("+") {
            none if none.is_empty() => "-".into(),
            columns => format!("-{columns}>"),
        };
        format!("{} {arrow} {}", end(l.from), end(l.to))
    };
    graph.links().iter().map(link).collect()
}

/// The first block with this name.
fn id(graph: &RowGraph, wanted: &str) -> BlockId {
    let found = graph.blocks().iter().find(|b| name(graph, b.id) == wanted);
    let all = names(graph);
    found
        .unwrap_or_else(|| panic!("{wanted} is not in {all:?}"))
        .id
}

fn list(graph: &RowGraph, id: BlockId) -> &ListContent {
    match &graph.block(id).unwrap().content {
        Content::List(list) => list,
        other => panic!("not a list: {other:?}"),
    }
}

fn row(graph: &RowGraph, id: BlockId) -> &RowContent {
    match &graph.block(id).unwrap().content {
        Content::Row(row) => row,
        other => panic!("not a row: {other:?}"),
    }
}

fn message(graph: &RowGraph, id: BlockId) -> String {
    graph.block(id).unwrap().message().expect("a message")
}
