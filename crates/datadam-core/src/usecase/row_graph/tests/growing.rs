//! Unfolding, folding in, and rows that are in the drawing already.

use super::*;

fn toggle(graph: &mut RowGraph, block: &str) {
    let block = id(graph, block);
    graph.toggle(block);
}

fn toggle_line(graph: &mut RowGraph, list: &str, line: usize) -> Option<BlockId> {
    let list = id(graph, list);
    graph.toggle_line(list, line)
}

/// Order 1044 with its customer unfolded.
fn with_customer(shop: &Shop) -> RowGraph {
    let mut graph = shop.open("orders", "1044 222 paid");
    toggle(&mut graph, "customer 222");
    shop.settle(&mut graph);
    graph
}

#[test]
fn customer_of_an_order_lists_that_order_marked_without_a_second_line() {
    let mut graph = with_customer(&Shop::usual());
    let start = graph.blocks()[0].id;
    let orders = id(&graph, "[orders]");
    assert_eq!(graph.block(orders).unwrap().side, Side::Left);
    assert_eq!(list(&graph, orders).line_state(0).marked, Some(start));
    assert_eq!(list(&graph, orders).line_state(1), LineState::default());
    let lines = lines(&graph);
    assert!(lines.contains(&"[orders] -customer_id> customer 222".into()));
    assert!(!lines.iter().any(|l| l.contains("[orders]:")), "{lines:?}");
    // A click on the mark goes to the block, and changes nothing.
    let before = names(&graph);
    assert_eq!(graph.toggle_line(orders, 0), Some(start));
    assert_eq!(names(&graph), before);
}

#[test]
fn order_from_the_customers_list_gets_no_second_customer() {
    let shop = Shop::usual();
    let mut graph = shop.open("customer", "222 Ann");
    assert_eq!(toggle_line(&mut graph, "[orders]", 0), None);
    shop.settle(&mut graph);
    assert_eq!(
        names(&graph),
        [
            "customer 222",
            "[orders]",
            "orders 1044",
            "[order_line]",
            "(No rows in: refund)"
        ]
    );
    assert_eq!(
        lines(&graph),
        [
            "[orders] -customer_id> customer 222",
            "orders 1044 - [orders]:0",
            "[order_line] -order_id> orders 1044",
            "(No rows in: refund) - orders 1044",
        ]
    );
    let opened = id(&graph, "orders 1044");
    let orders = id(&graph, "[orders]");
    assert_eq!(list(&graph, orders).line_state(0).opened, Some(opened));
    // A second click takes it away.
    assert_eq!(graph.toggle_line(orders, 0), None);
    assert_eq!(names(&graph), ["customer 222", "[orders]"]);
}

#[test]
fn the_row_a_list_belongs_to_is_not_looked_up_again() {
    // Without a primary key it could not be recognised either.
    let mut shop = Shop::usual();
    shop.tables[0].1 = "";
    let mut graph = shop.open("customer", "222 Ann");
    toggle_line(&mut graph, "[orders]", 0);
    for lookup in graph.next_lookups() {
        assert!(!matches!(lookup.wanted, Wanted::Row { .. }), "{lookup:?}");
        graph.answer(lookup.id, shop.answer(&lookup.wanted));
    }
    shop.settle(&mut graph);
    let customers = graph.blocks().iter().filter(|b| b.table == "customer");
    assert_eq!(customers.count(), 1);
}

/// Two orders of one customer, and a gift from one order to the other.
pub(super) fn gifts() -> Shop {
    Shop::usual()
        .table("gift", "id", "id from_id to_id", &["1 1044 1045"])
        .key("gift", "from_id", "orders", "id")
        .key("gift", "to_id", "orders", "id")
}

#[test]
fn row_already_there_gets_the_line() {
    let shop = gifts();
    let mut graph = shop.open("orders", "1044 222 paid");
    toggle_line(&mut graph, "[gift]", 0);
    shop.settle(&mut graph);
    // Gift 1 refers to order 1045, which has the same customer as 1044.
    toggle(&mut graph, "orders 1045");
    shop.settle(&mut graph);
    let all = names(&graph);
    assert_eq!(all.iter().filter(|n| *n == "customer 222").count(), 1);
    let line = "orders 1045 -customer_id> customer 222".to_string();
    assert!(lines(&graph).contains(&line), "{:?}", lines(&graph));
}

#[test]
fn marked_line_gets_a_line_to_a_row_that_came_from_elsewhere() {
    let shop = gifts();
    let mut graph = shop.open("orders", "1044 222 paid");
    toggle_line(&mut graph, "[gift]", 0);
    shop.settle(&mut graph);
    toggle(&mut graph, "customer 222");
    shop.settle(&mut graph);
    let other = id(&graph, "orders 1045");
    let orders = id(&graph, "[orders]");
    assert_eq!(list(&graph, orders).line_state(1).marked, Some(other));
    assert!(lines(&graph).contains(&"orders 1045 - [orders]:1".into()));

    // Unfolded, the order itself points to the customer: still one line.
    toggle(&mut graph, "orders 1045");
    shop.settle(&mut graph);
    let lines = lines(&graph);
    assert!(lines.contains(&"orders 1045 -customer_id> customer 222".into()));
    assert!(!lines.contains(&"orders 1045 - [orders]:1".into()));
}

#[test]
fn row_is_recognised_by_its_fetched_key() {
    let mut shop = Shop::default()
        .table("country", "code", "code name", &["NL Holland"])
        .table("city", "id", "id country", &["1 nl", "2 Nl"])
        .key("city", "country", "country", "code");
    shop.ignore_case = true;
    let mut graph = shop.open("city", "1 nl");
    assert_eq!(names(&graph), ["city 1", "country NL"]);
    toggle(&mut graph, "country NL");
    shop.settle(&mut graph);
    let other = toggle_line(&mut graph, "[city]", 1);
    assert_eq!(other, None);
    shop.settle(&mut graph);
    assert_eq!(names(&graph), ["city 1", "country NL", "[city]", "city 2"]);

    // From the country, a city that writes it in another way.
    let shop = shop
        .table("mayor", "id", "id city_id country", &["9 1 nL"])
        .key("mayor", "city_id", "city", "id")
        .key("mayor", "country", "country", "code");
    let mut graph = shop.open("mayor", "9 1 nL");
    toggle(&mut graph, "city 1");
    shop.settle(&mut graph);
    let countries = names(&graph);
    let countries = countries.iter().filter(|n| *n == "country NL");
    assert_eq!(countries.count(), 1);
}

#[test]
fn self_reference_ends() {
    let shop = Shop::default()
        .table("person", "id", "id boss", &["1 1", "5 1", "6 5"])
        .key("person", "boss", "person", "id");
    let mut graph = shop.open("person", "5 1");
    assert_eq!(names(&graph), ["person 5", "person 1", "[person]"]);
    toggle(&mut graph, "person 1");
    shop.settle(&mut graph);
    // Person 1 is their own boss: a line from the block to itself.
    assert_eq!(
        lines(&graph),
        [
            "person 5 -boss> person 1",
            "[person] -boss> person 1",
            "[person] -boss> person 5",
            "person 1 -boss> person 1",
        ]
    );
    assert_eq!(graph.blocks().len(), 4);
    let top = graph.blocks()[2].id;
    let states = [0, 1].map(|line| list(&graph, top).line_state(line).marked);
    assert_eq!(
        states,
        [Some(id(&graph, "person 1")), Some(id(&graph, "person 5"))]
    );
}

#[test]
fn row_without_primary_key_is_not_recognised() {
    let mut shop = Shop::usual();
    shop.tables[1].1 = "";
    let mut graph = shop.open("orders", "1044 222 paid");
    let customer = graph.blocks()[1].id;
    graph.toggle(customer);
    shop.settle(&mut graph);
    let orders = graph.blocks().iter().find(|b| b.parent == Some(customer));
    let orders = orders.unwrap().id;
    assert_eq!(list(&graph, orders).line_state(0), LineState::default());
    let before = graph.blocks().len();
    graph.toggle_line(orders, 0);
    shop.settle(&mut graph);
    assert!(graph.blocks().len() > before);
    // It still knows where it was opened, so there is no second customer.
    let customers = names(&graph);
    let customers = customers.iter().filter(|n| n.starts_with("customer"));
    assert_eq!(customers.count(), 1);
    assert!(list(&graph, orders).line_state(0).opened.is_some());
}

#[test]
fn row_with_a_binary_key_is_recognised_when_the_whole_key_is_there() {
    let shop = |id: &'static str| {
        let mut shop = Shop::default()
            .table("tag", "id", "id name", &["1 red"])
            .table("thing", "id", "id tag_id", &[])
            .key("thing", "tag_id", "tag", "id");
        shop.tables[1].3 = vec![format!("{id} 1")];
        shop
    };
    let marked = |id: &'static str| {
        let shop = shop(id);
        let mut graph = shop.open("thing", &format!("{id} 1"));
        toggle(&mut graph, "tag 1");
        shop.settle(&mut graph);
        let things = self::id(&graph, "[thing]");
        list(&graph, things).line_state(0).marked.is_some()
    };
    assert!(marked("0xAB"));
    assert!(!marked("0xAB…"));
}

#[test]
fn folding_takes_everything_beyond_and_keeps_the_data() {
    let shop = Shop::usual();
    let mut graph = with_customer(&shop);
    toggle_line(&mut graph, "[orders]", 1);
    shop.settle(&mut graph);
    let grown: Vec<BlockId> = graph.blocks().iter().map(|b| b.id).collect();
    assert_eq!(grown.len(), 8);
    let picture = (names(&graph), lines(&graph));

    toggle(&mut graph, "customer 222");
    assert_eq!(graph.blocks().len(), 4);
    assert!(!row(&graph, id(&graph, "customer 222")).open);

    toggle(&mut graph, "customer 222");
    assert!(graph.next_lookups().is_empty());
    assert_eq!((names(&graph), lines(&graph)), picture);
    let again: Vec<BlockId> = graph.blocks().iter().map(|b| b.id).collect();
    assert_eq!(again, grown);
}

#[test]
fn starting_block_folds_too() {
    let shop = Shop::usual();
    let mut graph = with_customer(&shop);
    let picture = lines(&graph);
    toggle(&mut graph, "orders 1044");
    assert_eq!(names(&graph), ["orders 1044"]);
    toggle(&mut graph, "orders 1044");
    assert_eq!(lines(&graph), picture);
}

/// Order 1044 with order 1045 opened from the customer's list, and the gift
/// from 1044 to 1045 with its line to that block.
fn gift_to_a_listed_order() -> (Shop, RowGraph) {
    let shop = gifts();
    let mut graph = with_customer(&shop);
    toggle_line(&mut graph, "[orders]", 1);
    shop.settle(&mut graph);
    // Order 1045 has a list of gifts as well.
    let gifts = graph
        .blocks()
        .iter()
        .find(|b| b.table == "gift" && b.side == Side::Right);
    let gifts = gifts.unwrap().id;
    graph.toggle_line(gifts, 0);
    shop.settle(&mut graph);
    (shop, graph)
}

const TO_1045: &str = "gift 1 -to_id> orders 1045";

#[test]
fn folded_block_with_a_line_from_elsewhere() {
    let (_, mut graph) = gift_to_a_listed_order();
    let picture = lines(&graph);
    assert!(picture.contains(&TO_1045.into()), "{picture:?}");
    toggle(&mut graph, "customer 222");
    assert!(!names(&graph).contains(&"orders 1045".into()));
    assert!(!lines(&graph).iter().any(|l| l.contains("-to_id>")));
    toggle(&mut graph, "customer 222");
    assert_eq!(lines(&graph), picture);
}

#[test]
fn line_of_a_row_that_was_taken_away_is_ordinary_again() {
    let shop = gifts();
    let mut graph = shop.open("orders", "1044 222 paid");
    toggle_line(&mut graph, "[gift]", 0);
    shop.settle(&mut graph);
    toggle(&mut graph, "customer 222");
    shop.settle(&mut graph);
    let orders = id(&graph, "[orders]");
    assert!(list(&graph, orders).line_state(1).marked.is_some());
    toggle_line(&mut graph, "[gift]", 0);
    assert_eq!(list(&graph, orders).line_state(1), LineState::default());
}

#[test]
fn reopened_row_that_moved_gets_a_line() {
    let (shop, mut graph) = gift_to_a_listed_order();
    toggle(&mut graph, "customer 222");
    // Meanwhile the order is opened from the gift.
    toggle(&mut graph, "gift 1");
    toggle(&mut graph, "gift 1");
    shop.settle(&mut graph);
    let moved = id(&graph, "orders 1045");
    assert_eq!(graph.block(moved).unwrap().side, Side::Right);

    toggle(&mut graph, "customer 222");
    let orders = id(&graph, "[orders]");
    assert_eq!(id(&graph, "orders 1045"), moved);
    assert_eq!(list(&graph, orders).line_state(1).marked, Some(moved));
    assert!(lines(&graph).contains(&"orders 1045 - [orders]:1".into()));

    // And when it goes there, the list can open it again.
    toggle(&mut graph, "gift 1");
    assert_eq!(list(&graph, orders).line_state(1), LineState::default());
    assert_eq!(graph.toggle_line(orders, 1), None);
    assert!(list(&graph, orders).line_state(1).opened.is_some());
}

#[test]
fn a_moved_row_stays_where_it_was_last_after_folding_all() {
    let (shop, mut graph) = gift_to_a_listed_order();
    toggle(&mut graph, "customer 222");
    toggle(&mut graph, "gift 1");
    toggle(&mut graph, "gift 1");
    shop.settle(&mut graph);
    toggle(&mut graph, "customer 222");
    let picture = (names(&graph), lines(&graph));
    toggle(&mut graph, "orders 1044");
    toggle(&mut graph, "orders 1044");
    assert_eq!((names(&graph), lines(&graph)), picture);
}

#[test]
fn twenty_relations_then_more() {
    let mut shop = Shop::default()
        .table("hub", "id", "id out_id", &["1 1"])
        .table("zone", "id", "id", &["1"])
        .key("hub", "out_id", "zone", "id");
    for i in 0..44 {
        let table: &'static str = format!("t{i:02}").leak();
        shop = shop
            .table(table, "id", "id hub_id", &["1 1"])
            .key(table, "hub_id", "hub", "id");
    }
    let mut graph = shop.open("hub", "1 1");
    let start = graph.blocks()[0].id;
    let all = names(&graph);
    // What it refers to first, then by the name of the table.
    assert_eq!(all.len(), 21);
    assert_eq!(all[1], "zone 1");
    assert_eq!(all[20], "[t18]");
    assert_eq!(graph.blocks()[0].parts().last(), Some(&Part::MoreRelations));
    assert_eq!(row(&graph, start).more_relations, 20);
    graph.more_relations(start);
    shop.settle(&mut graph);
    assert_eq!(graph.blocks().len(), 41);
    assert_eq!(row(&graph, start).more_relations, 5);
    graph.more_relations(start);
    shop.settle(&mut graph);
    assert_eq!(graph.blocks().len(), 46);
    assert_eq!(row(&graph, start).more_relations, 0);
    assert!(!graph.blocks()[0].parts().contains(&Part::MoreRelations));
}

/// A chain of tables with 20 relations each.
pub(super) fn bush() -> Shop {
    let mut shop = Shop::default().table("t", "id", "id up", &["0 ~"]);
    for i in 0..20 {
        let column: &'static str = format!("up{i:02}").leak();
        shop = shop.key("t", column, "t", "id");
    }
    let names: Vec<String> = (0..20).map(|i| format!("up{i:02}")).collect();
    shop.tables[0].2 = format!("id {}", names.join(" ")).leak();
    let rows = (0..20).map(|n| {
        let ups: Vec<String> = (0..20).map(|i| (n * 20 + i + 1).to_string()).collect();
        format!("{n} {}", ups.join(" "))
    });
    let leaves = (20..=400).map(|n| format!("{n}{}", " ~".repeat(20)));
    shop.tables[0].3 = rows.chain(leaves).collect();
    shop
}

/// Unfolds the rows of a [`bush`] until the drawing is full, and returns the
/// first one that is still folded.
fn fill(shop: &Shop, graph: &mut RowGraph) -> usize {
    let mut next = 1;
    while !graph.is_full() {
        toggle(graph, &format!("t {next}"));
        shop.settle(graph);
        assert!(graph.blocks().len() <= MAX_BLOCKS);
        next += 1;
    }
    next
}

#[test]
fn stops_at_two_hundred_blocks() {
    let shop = bush();
    let first = shop.tables[0].3[0].clone();
    let mut graph = shop.open("t", &first);
    let next = fill(&shop, &mut graph);
    let before = names(&graph);
    assert_eq!(before.len(), MAX_BLOCKS);
    toggle(&mut graph, &format!("t {next}"));
    assert_eq!(names(&graph), before);
    assert!(!row(&graph, id(&graph, &format!("t {next}"))).open);
    // Folding in makes room.
    toggle(&mut graph, "t 1");
    assert!(!graph.is_full());
}

/// Otherwise it would appear by itself as soon as there is room.
#[test]
fn a_click_in_a_full_drawing_is_not_kept_for_later() {
    let shop = bush()
        .table("note", "id", "id t_id", &["1 0", "2 0"])
        .key("note", "t_id", "t", "id");
    let first = shop.tables[0].3[0].clone();
    let mut graph = shop.open("t", &first);
    let start = graph.blocks()[0].id;
    // The list of notes is among the next twenty.
    graph.more_relations(start);
    shop.settle(&mut graph);
    fill(&shop, &mut graph);
    let before = names(&graph);
    assert_eq!(row(&graph, start).more_relations, 1);

    assert_eq!(toggle_line(&mut graph, "[note]", 0), None);
    graph.more_relations(start);
    assert_eq!(names(&graph), before);
    assert_eq!(row(&graph, start).more_relations, 1);

    toggle(&mut graph, "t 1");
    assert!(!graph.is_full());
    assert!(!names(&graph).contains(&"note 1".into()));
}

#[test]
fn every_column_of_the_key_tells_rows_apart() {
    let shop = Shop::usual();
    let mut graph = shop.open("order_line", "1044 1 10");
    let start = graph.blocks()[0].id;
    toggle(&mut graph, "orders 1044");
    shop.settle(&mut graph);
    let lines = id(&graph, "[order_line]");
    assert_eq!(list(&graph, lines).line_state(0).marked, Some(start));
    assert_eq!(list(&graph, lines).line_state(1), LineState::default());
    assert_eq!(graph.toggle_line(lines, 1), None);
    shop.settle(&mut graph);
    assert!(names(&graph).contains(&"order_line 1044 2".into()));
}

#[test]
fn the_database_tells_rows_apart() {
    let shop = Shop::default()
        .table("item", "id", "id stock_id", &["1 1"])
        .table("stock.item", "id", "id", &["1"])
        .key("item", "stock_id", "stock.item", "id");
    let graph = shop.open("item", "1 1");
    assert_eq!(names(&graph), ["item 1", "stock.item 1"]);
    assert_eq!(lines(&graph), ["item 1 -stock_id> stock.item 1"]);
}

/// The hub leads to x in two ways: by a and m, and by b.
#[test]
fn a_shared_row_comes_back_with_a_row_further_on() {
    let shop = Shop::default()
        .table("hub", "id", "id a_id b_id", &["1 1 1"])
        .table("a", "id", "id m_id", &["1 1"])
        .table("b", "id", "id x_id", &["1 1"])
        .table("m", "id", "id x_id", &["1 1"])
        .table("x", "id", "id", &["1"])
        .key("hub", "a_id", "a", "id")
        .key("hub", "b_id", "b", "id")
        .key("a", "m_id", "m", "id")
        .key("b", "x_id", "x", "id")
        .key("m", "x_id", "x", "id");
    let mut graph = shop.open("hub", "1 1 1");
    for block in ["b 1", "a 1", "m 1"] {
        toggle(&mut graph, block);
        shop.settle(&mut graph);
    }
    let by_m = "m 1 -x_id> x 1".to_string();
    let count = |graph: &RowGraph| names(graph).iter().filter(|n| *n == "x 1").count();
    assert_eq!(count(&graph), 1);
    assert!(lines(&graph).contains(&by_m));

    toggle(&mut graph, "a 1");
    toggle(&mut graph, "b 1");
    assert_eq!(count(&graph), 0);
    toggle(&mut graph, "a 1");
    assert!(row(&graph, id(&graph, "m 1")).open);
    assert_eq!(count(&graph), 1);
    assert!(lines(&graph).contains(&by_m));
}

#[test]
fn a_row_opened_from_its_line_again_has_its_relations() {
    let shop = Shop::usual();
    let mut graph = shop.open("customer", "222 Ann");
    toggle_line(&mut graph, "[orders]", 0);
    shop.settle(&mut graph);
    let picture = (names(&graph), lines(&graph));
    toggle(&mut graph, "orders 1044");
    toggle_line(&mut graph, "[orders]", 0);
    assert_eq!(names(&graph), ["customer 222", "[orders]"]);
    toggle_line(&mut graph, "[orders]", 0);
    assert_eq!((names(&graph), lines(&graph)), picture);
}
