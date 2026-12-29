//! What the drawing shows of a row and its direct relations.

use super::*;

#[test]
fn start_shows_direct_relations_both_ways() {
    let graph = Shop::usual().open("orders", "1044 222 paid");
    assert_eq!(
        names(&graph),
        [
            "orders 1044",
            "customer 222",
            "[order_line]",
            "(No rows in: refund)"
        ]
    );
    let sides: Vec<Side> = graph.blocks().iter().map(|b| b.side).collect();
    assert_eq!(sides, [Side::Start, Side::Left, Side::Right, Side::Right]);
    assert_eq!(
        lines(&graph),
        [
            "orders 1044 -customer_id> customer 222",
            "[order_line] -order_id> orders 1044",
            "(No rows in: refund) - orders 1044",
        ]
    );
}

#[test]
fn title_has_the_key() {
    let shop = Shop::usual().table("log", "", "at text", &["1 hi"]);
    let mut graph = shop.open_only("orders", "1044 222 paid");
    assert_eq!(graph.title(), "orders");
    shop.settle(&mut graph);
    assert_eq!(graph.title(), "orders 1044");
    assert_eq!(
        shop.open("order_line", "1044 2 20").title(),
        "order_line 1044, 2"
    );
    assert_eq!(shop.open("log", "1 hi").title(), "log");
}

#[test]
fn starting_row_is_shown_at_once_and_fetched_again() {
    let shop = Shop::usual();
    let mut graph = shop.open_only("orders", "1044 222 old");
    let start = graph.blocks()[0].id;
    let status = |graph: &RowGraph| {
        let row = row(graph, start);
        let last = row.field(row.columns() - 1).unwrap();
        last.cell.to_clipboard()
    };
    assert_eq!(graph.blocks()[0].status, Status::Loading);
    assert_eq!(status(&graph), "old");
    shop.settle(&mut graph);
    assert_eq!(graph.blocks()[0].status, Status::Ready);
    assert_eq!(status(&graph), "paid");
}

#[test]
fn relations_follow_the_row_as_it_is_now() {
    let graph = Shop::usual().open("orders", "1044 223 old");
    assert_eq!(names(&graph)[1], "customer 222");
}

#[test]
fn starting_row_that_is_gone_says_so() {
    let graph = Shop::usual().open("orders", "9 222 paid");
    assert_eq!(graph.blocks().len(), 1);
    let start = graph.blocks()[0].id;
    assert_eq!(message(&graph, start), "No row in orders with id = 9");
    assert_eq!(graph.blocks()[0].parts(), [Part::Message]);
    assert_eq!(graph.title(), "orders 9");
}

#[test]
fn starting_row_without_primary_key_keeps_its_values() {
    let shop = Shop::usual()
        .table("log", "", "order_id text", &["1044 hi"])
        .key("log", "order_id", "orders", "id");
    let mut graph = shop.open_only("log", "1044 changed");
    shop.settle(&mut graph);
    assert_eq!(graph.blocks()[0].status, Status::Ready);
    let start = row(&graph, graph.blocks()[0].id);
    assert_eq!(start.field(1).unwrap().cell.to_clipboard(), "changed");
    assert_eq!(graph.blocks()[0].filter(), None);
    assert_eq!(names(&graph)[1], "orders 1044");
}

#[test]
fn two_keys_to_one_table_give_two_blocks() {
    let shop = Shop::default()
        .table("address", "id", "id street", &["1 Mill", "2 Park"])
        .table("orders", "id", "id billing shipping", &["7 1 2"])
        .key("orders", "billing", "address", "id")
        .key("orders", "shipping", "address", "id");
    let graph = shop.open("orders", "7 1 2");
    assert_eq!(
        lines(&graph),
        [
            "orders 7 -billing> address 1",
            "orders 7 -shipping> address 2"
        ]
    );
    // From the other side one key has rows and the other does not.
    let graph = shop.open("address", "1 Mill");
    assert_eq!(
        names(&graph),
        ["address 1", "[orders]", "(No rows in: orders (shipping))"]
    );
    assert_eq!(list(&graph, graph.blocks()[1].id).key_columns, ["billing"]);
}

#[test]
fn two_keys_to_the_same_row_are_two_lines_to_one_block() {
    let shop = Shop::default()
        .table("address", "id", "id street", &["1 Mill"])
        .table("orders", "id", "id billing shipping", &["7 1 1"])
        .key("orders", "billing", "address", "id")
        .key("orders", "shipping", "address", "id");
    let graph = shop.open("orders", "7 1 1");
    assert_eq!(names(&graph), ["orders 7", "address 1"]);
    assert_eq!(
        lines(&graph),
        [
            "orders 7 -billing> address 1",
            "orders 7 -shipping> address 1"
        ]
    );
}

#[test]
fn null_key_gives_no_block() {
    let shop = Shop::default()
        .table("a", "x y", "x y", &["1 2"])
        .table("b", "id", "id ax ay", &["1 1 ~", "2 1 2"])
        .key("b", "ax ay", "a", "x y");
    let graph = shop.open("b", "1 1 ~");
    assert_eq!(names(&graph), ["b 1"]);
    // There are keys, so this is not a table without them.
    assert_eq!(graph.blocks()[0].message(), None);

    let graph = shop.open("b", "2 1 2");
    assert_eq!(lines(&graph), ["b 2 -ax+ay> a 1 2"]);
    let graph = shop.open("a", "1 2");
    assert_eq!(lines(&graph), ["[b] -ax+ay> a 1 2"]);
}

#[test]
fn nothing_refers_to_null() {
    let shop = Shop::default()
        .table("user", "id", "id code", &["1 ~"])
        .table("visit", "id", "id code", &["5 ~"])
        .key("visit", "code", "user", "code");
    let graph = shop.open("user", "1 ~");
    assert_eq!(names(&graph), ["user 1", "(No rows in: visit)"]);
}

#[test]
fn binary_key_says_so() {
    let shop = Shop::default()
        .table("thing", "id", "id name", &["0xAB x"])
        .table("part", "id", "id thing_id", &["1 0xAB"])
        .key("part", "thing_id", "thing", "id");
    let text = "Binary keys are not supported yet";
    for (table, values) in [("part", "1 0xAB"), ("thing", "0xAB x")] {
        let graph = shop.open(table, values);
        assert_eq!(graph.blocks().len(), 2, "{table}");
        let other = &graph.blocks()[1];
        assert_eq!(other.message().as_deref(), Some(text));
        assert_eq!(other.parts(), [Part::Message]);
        assert_eq!(other.filter(), None);
    }
    assert_eq!(shop.open("thing", "0xAB x").title(), "thing");
}

#[test]
fn column_that_was_not_read_says_so() {
    let shop = Shop::default()
        .table("customer", "id", "id", &["1"])
        .table("orders", "id", "id", &["7"])
        .key("orders", "hidden_id", "customer", "id");
    let graph = shop.open("orders", "7");
    let other = &graph.blocks()[1];
    assert_eq!(other.status, Status::NoColumn("hidden_id".into()));
    assert!(other.message().unwrap().contains("hidden_id"));
}

#[test]
fn missing_row_says_so() {
    let shop = Shop::usual();
    let mut graph = shop.open_only("orders", "1044 222 paid");
    let mut gone = shop.clone();
    gone.tables[0].3.clear();
    gone.settle(&mut graph);
    let customer = graph.blocks()[1].id;
    assert_eq!(
        message(&graph, customer),
        "No row in customer with id = 222"
    );
    // There is nothing to unfold.
    graph.toggle(customer);
    assert_eq!(graph.blocks().len(), 4);
}

#[test]
fn table_without_foreign_keys_says_so() {
    let shop = Shop::default().table("setting", "name", "name value", &["a 1"]);
    let graph = shop.open("setting", "a 1");
    let start = &graph.blocks()[0];
    assert_eq!(
        start.message().as_deref(),
        Some("No foreign keys to or from this table")
    );
    assert_eq!(
        start.parts(),
        [Part::Field(0), Part::Field(1), Part::Message]
    );
}

#[test]
fn empty_relations_share_one_block() {
    let shop = Shop::usual()
        .table("review", "id", "id order_id", &[])
        .key("review", "order_id", "orders", "id")
        .table("stock.move", "id", "id order_id", &[])
        .key("stock.move", "order_id", "orders", "id");
    let graph = shop.open("orders", "1046 223 open");
    assert_eq!(
        names(&graph),
        [
            "orders 1046",
            "customer 223",
            "(No rows in: stock.move, order_line, refund, review)"
        ]
    );
}

#[test]
fn two_empty_keys_of_one_table_are_named_once() {
    let shop = Shop::default()
        .table("address", "id", "id", &["1"])
        .table("orders", "id", "id billing shipping", &[])
        .key("orders", "billing", "address", "id")
        .key("orders", "shipping", "address", "id");
    assert_eq!(names(&shop.open("address", "1"))[1], "(No rows in: orders)");
}

fn numbered(rows: usize) -> Shop {
    let mut shop = Shop::default()
        .table("customer", "id", "id", &["1"])
        .table("orders", "id", "customer_id note id", &[])
        .key("orders", "customer_id", "customer", "id");
    shop.tables[1].3 = (1..=rows).map(|n| format!("1 n{n} {n}")).collect();
    shop
}

#[test]
fn list_shows_five_then_five_more_up_to_fifty() {
    let mut graph = numbered(60).open("customer", "1");
    let orders = graph.blocks()[1].id;
    assert_eq!(list(&graph, orders).count().as_deref(), Some("50+ rows"));
    let mut expected: Vec<Part> = (0..5).map(Part::Line).collect();
    expected.push(Part::ShowMore);
    assert_eq!(graph.block(orders).unwrap().parts(), expected);
    graph.show_more(orders);
    assert_eq!(graph.block(orders).unwrap().parts().len(), 11);
    // It has them already.
    assert!(graph.next_lookups().is_empty());
    for _ in 0..8 {
        graph.show_more(orders);
    }
    let parts = graph.block(orders).unwrap().parts();
    assert_eq!(parts.len(), 51);
    assert_eq!(parts[50], Part::OpenTable);
}

#[test]
fn list_says_how_many_rows_there_are() {
    for (rows, text, last) in [
        (1, "1 row", Part::Line(0)),
        (7, "7 rows", Part::ShowMore),
        (50, "50 rows", Part::ShowMore),
    ] {
        let mut graph = numbered(rows).open("customer", "1");
        let orders = graph.blocks()[1].id;
        assert_eq!(list(&graph, orders).count().as_deref(), Some(text));
        let parts = graph.block(orders).unwrap().parts();
        assert_eq!(parts.last(), Some(&last));
        for _ in 0..10 {
            graph.show_more(orders);
        }
        let parts = graph.block(orders).unwrap().parts();
        assert_eq!(parts.last(), Some(&Part::Line(rows - 1)));
    }
}

#[test]
fn list_line_leaves_out_the_key_that_led_there() {
    let line = |shop: &Shop, table, values| {
        let graph = shop.open(table, values);
        let block = graph.blocks().iter().find(|b| b.side == Side::Right);
        let list = list(&graph, block.unwrap().id);
        let cells = list
            .line(0)
            .map(|(c, v)| (c.name.clone(), v.to_clipboard()));
        cells.collect::<Vec<_>>()
    };
    let pair = |a: &str, b: &str| (a.to_string(), b.to_string());
    // The primary key first, wherever it is in the table.
    assert_eq!(
        line(&numbered(1), "customer", "1"),
        [pair("id", "1"), pair("note", "n1")]
    );
    // Also when it is part of the primary key.
    assert_eq!(
        line(&Shop::usual(), "orders", "1044 222 paid"),
        [pair("line", "1"), pair("amount", "10")]
    );
}

#[test]
fn block_shows_key_columns_first_and_eight_at_most() {
    let shop = Shop::default()
        .table("customer", "id", "id", &["5"])
        .table(
            "orders",
            "nr shop",
            "a b shop c customer_id d e nr f g",
            &["1 2 3 4 5 6 7 8 9 10"],
        )
        .key("orders", "customer_id", "customer", "id");
    let mut graph = shop.open("orders", "1 2 3 4 5 6 7 8 9 10");
    let start = graph.blocks()[0].id;
    let shown = |graph: &RowGraph| -> Vec<String> {
        let parts = graph.block(start).unwrap().parts();
        let fields = parts.into_iter().filter_map(|p| match p {
            Part::Field(i) => row(graph, start).field(i),
            _ => None,
        });
        fields.map(|f| f.column.name.clone()).collect()
    };
    let first = ["nr", "shop", "customer_id", "a", "b", "c", "d", "e"];
    assert_eq!(shown(&graph), first);
    assert_eq!(row(&graph, start).columns(), 10);
    assert!(graph.blocks()[0].parts().contains(&Part::Columns));
    assert_eq!(
        row(&graph, start).field(2).unwrap().kind,
        FieldKind::ForeignKey
    );

    graph.show_columns(start, true);
    assert_eq!(shown(&graph)[8..], ["f", "g"]);
    assert!(row(&graph, start).shows_all());
    assert!(graph.blocks()[0].parts().contains(&Part::Columns));
    graph.show_columns(start, false);
    assert_eq!(shown(&graph), first);
}

#[test]
fn a_table_elsewhere_has_its_database_in_the_header() {
    let shop = Shop::default()
        .table("stock.item", "id", "id", &["1"])
        .table("orders", "id", "id item_id", &["7 1"])
        .key("orders", "item_id", "stock.item", "id");
    let graph = shop.open("orders", "7 1");
    assert_eq!(names(&graph), ["orders 7", "stock.item 1"]);
    let graph = shop.open("stock.item", "1");
    assert_eq!(names(&graph), ["item 1", "[shop.orders]"]);
}

#[test]
fn open_table_filters_on_the_row_or_the_key() {
    let graph = Shop::usual().open("orders", "1044 222 paid");
    let filters: Vec<Option<String>> = graph
        .blocks()
        .iter()
        .map(|b| b.filter().map(RowKey::label))
        .collect();
    let key = |s: &str| Some(s.to_string());
    assert_eq!(
        filters,
        [
            key("id = 1044"),
            key("id = 222"),
            key("order_id = 1044"),
            None
        ]
    );
}

#[test]
fn knows_the_row_it_was_opened_from() {
    let shop = Shop::usual().table("log", "", "at text", &["1 hi"]);
    let cells = |row: &str| -> Vec<Cell> { words(row).iter().map(|v| cell(v)).collect() };
    let same = |graph: &RowGraph, table: &str, names: &str, row: &str| {
        graph.starts_with("shop", table, &columns(names), &cells(row))
    };
    let names = "id customer_id status";
    let mut graph = shop.open_only("orders", "1044 222 paid");
    assert!(same(&graph, "orders", names, "1044 222 paid"));
    shop.settle(&mut graph);
    // Another value in the grid, but still the same row.
    assert!(same(&graph, "orders", names, "1044 222 sent"));
    assert!(!same(&graph, "orders", names, "1045 222 paid"));
    assert!(!same(&graph, "refund", names, "1044 222 paid"));
    assert!(!graph.starts_with("other", "orders", &columns(names), &cells("1044 222 paid")));

    let graph = shop.open("log", "1 hi");
    assert!(same(&graph, "log", "at text", "1 hi"));
    assert!(!same(&graph, "log", "at text", "1 ho"));
}

#[test]
fn relations_are_in_the_order_of_the_table_names() {
    let shop = Shop::default()
        .table("orders", "id", "id zone_id area_id", &["7 1 2"])
        .table("zone", "id", "id", &["1"])
        .table("area", "id", "id", &["2"])
        .key("orders", "zone_id", "zone", "id")
        .key("orders", "area_id", "area", "id");
    let graph = shop.open("orders", "7 1 2");
    assert_eq!(names(&graph), ["orders 7", "area 2", "zone 1"]);
}

/// Nothing refers to NULL, so those lists are known to be empty before they
/// are shown.
#[test]
fn only_relations_that_are_shown_are_named_as_empty() {
    let mut shop = Shop::default().table("hub", "id", "id code", &["1 ~"]);
    for i in 0..25 {
        let table: &'static str = format!("t{i:02}").leak();
        shop = shop
            .table(table, "id", "id hub_code", &[])
            .key(table, "hub_code", "hub", "code");
    }
    let mut graph = shop.open("hub", "1 ~");
    let named = |graph: &RowGraph| match &graph.blocks()[1].content {
        Content::Empty(tables) => tables.clone(),
        other => panic!("{other:?}"),
    };
    let tables = named(&graph);
    assert_eq!((tables.len(), tables[19].as_str()), (20, "t19"));
    graph.more_relations(graph.blocks()[0].id);
    shop.settle(&mut graph);
    assert_eq!(named(&graph).len(), 25);
}

#[test]
fn a_foreign_key_may_write_a_column_in_another_case() {
    let shop = Shop::default()
        .table("customer", "id", "id", &["222"])
        .table("orders", "id", "id customer_id", &["7 222"])
        .key("orders", "Customer_ID", "customer", "id");
    let graph = shop.open("orders", "7 222");
    assert_eq!(names(&graph), ["orders 7", "customer 222"]);
    let start = row(&graph, graph.blocks()[0].id);
    assert_eq!(start.field(1).unwrap().kind, FieldKind::ForeignKey);
}
