//! Which lookups go out, and what their answers do.

use super::*;

fn failed(message: &str) -> LookupError {
    LookupError::Failed(message.into())
}

fn status(graph: &RowGraph, block: usize) -> &Status {
    &graph.blocks()[block].status
}

/// A row with nine tables that refer to it.
fn wide() -> Shop {
    let mut shop = Shop::default().table("hub", "id", "id", &["1", "2"]);
    for table in ["a", "b", "c", "d", "e", "f", "g", "h", "i"] {
        shop = shop
            .table(table, "id", "id hub_id", &["1 1"])
            .key(table, "hub_id", "hub", "id");
    }
    shop
}

/// `wide` with its starting row there, and nothing else.
fn started(shop: &Shop) -> RowGraph {
    let mut graph = shop.open_only("hub", "1");
    for _ in 0..2 {
        let lookup = graph.next_lookups().remove(0);
        graph.answer(lookup.id, shop.answer(&lookup.wanted));
    }
    graph
}

#[test]
fn starts_with_the_keys_and_then_the_row() {
    let shop = Shop::usual();
    let mut graph = shop.open_only("orders", "1044 222 paid");
    let (database, table) = ("shop".to_string(), "orders".to_string());
    let first = graph.next_lookups();
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].wanted, Wanted::Relations { database, table });
    assert_eq!(first[0].time_limit, Duration::from_secs(10));
    assert!(graph.next_lookups().is_empty());
    graph.answer(first[0].id, shop.answer(&first[0].wanted));
    let second = graph.next_lookups();
    assert_eq!(second.len(), 1);
    assert!(matches!(second[0].wanted, Wanted::Row { .. }));
}

#[test]
fn a_list_asks_for_fifty_rows_and_the_keys_only_when_it_has_rows() {
    let shop = Shop::usual();
    let mut graph = shop.open_only("orders", "1044 222 paid");
    let mut tables = Vec::new();
    loop {
        let lookups = graph.next_lookups();
        if lookups.is_empty() {
            break;
        }
        for lookup in lookups {
            match &lookup.wanted {
                Wanted::Relations { table, .. } => tables.push(table.clone()),
                Wanted::Referring { limit, .. } => assert_eq!(*limit, 50),
                Wanted::Row { .. } => {}
            }
            graph.answer(lookup.id, shop.answer(&lookup.wanted));
        }
    }
    tables.sort();
    assert_eq!(tables, ["customer", "order_line", "orders"]);
}

#[test]
fn at_most_four_lookups() {
    let shop = wide();
    let mut graph = started(&shop);
    let mut out = graph.next_lookups();
    assert_eq!(out.len(), 4);
    assert!(graph.next_lookups().is_empty());
    let mut answered = 0;
    while let Some(lookup) = out.pop() {
        graph.answer(lookup.id, shop.answer(&lookup.wanted));
        answered += 1;
        out.extend(graph.next_lookups());
        assert!(out.len() <= 4);
    }
    assert_eq!(answered, 18);
    assert!(graph.blocks().iter().all(|b| b.status == Status::Ready));
}

#[test]
fn late_answer_frees_its_slot() {
    let shop = wide();
    let mut graph = started(&shop);
    let out = graph.next_lookups();
    let start = graph.blocks()[0].id;
    graph.toggle(start);
    assert_eq!(graph.blocks().len(), 1);
    // The ones that waited are dropped.
    assert!(graph.next_lookups().is_empty());
    for lookup in &out[..3] {
        graph.answer(lookup.id, shop.answer(&lookup.wanted));
    }
    assert_eq!(names(&graph), ["hub 1"]);
    // Unfolded again: the one that still runs is not asked twice.
    graph.toggle(start);
    let again = graph.next_lookups();
    assert_eq!(again.len(), 3);
    assert!(again.iter().all(|l| l.wanted != out[3].wanted));
    // An answer that comes twice does nothing.
    graph.answer(out[0].id, Answer::Referring(Err(failed("late"))));
    assert!(graph.next_lookups().is_empty());
    for lookup in again.iter().chain(&out[3..]) {
        graph.answer(lookup.id, shop.answer(&lookup.wanted));
    }
    shop.settle(&mut graph);
    assert_eq!(graph.blocks().len(), 10);
    assert!(graph.blocks().iter().all(|b| b.status == Status::Ready));
}

#[test]
fn a_late_answer_with_the_keys_of_a_table_frees_its_slot() {
    let shop = Shop::usual();
    let mut graph = shop.open_only("orders", "1044 222 paid");
    let mut late = Vec::new();
    while late.is_empty() {
        for lookup in graph.next_lookups() {
            match &lookup.wanted {
                Wanted::Relations { table, .. } if table == "customer" => late.push(lookup),
                wanted => graph.answer(lookup.id, shop.answer(wanted)),
            }
        }
    }
    let start = graph.blocks()[0].id;
    graph.toggle(start);
    graph.answer(late[0].id, Answer::Relations(Err(failed("late"))));
    graph.toggle(start);
    shop.settle(&mut graph);
    assert_eq!(names(&graph)[1], "customer 222");
    assert_eq!(status(&graph, 1), &Status::Ready);
}

#[test]
fn failed_block_leaves_the_others() {
    let shop = Shop::usual();
    let mut graph = shop.open_only("orders", "1044 222 paid");
    loop {
        let lookups = graph.next_lookups();
        if lookups.is_empty() {
            break;
        }
        for lookup in lookups {
            let answer = match &lookup.wanted {
                Wanted::Referring { table, .. } if table == "order_line" => {
                    Answer::Referring(Err(failed("no access")))
                }
                wanted => shop.answer(wanted),
            };
            graph.answer(lookup.id, answer);
        }
    }
    let block = &graph.blocks()[2];
    assert_eq!(block.parts(), [Part::Message, Part::Retry]);
    assert_eq!(block.message().as_deref(), Some("no access"));
    assert_eq!(block.slow_key(), None);
    for other in [0, 1, 3] {
        assert_eq!(status(&graph, other), &Status::Ready);
    }
    // Trying again gives what was missing.
    let block = block.id;
    graph.retry(block);
    assert_eq!(graph.block(block).unwrap().parts(), [Part::Spinner]);
    shop.settle(&mut graph);
    assert_eq!(status(&graph, 2), &Status::Ready);
}

#[test]
fn retry_allows_sixty_seconds() {
    let shop = wide();
    let mut graph = started(&shop);
    let first = graph.next_lookups().remove(0);
    assert_eq!(first.time_limit, Duration::from_secs(10));
    let list = graph.blocks()[1].id;
    // There is nothing to try again yet.
    graph.retry(list);
    graph.answer(first.id, Answer::Referring(Err(LookupError::TimedOut)));
    assert_eq!(message(&graph, list), "Took longer than 10 seconds.");
    let block = graph.block(list).unwrap();
    assert_eq!(block.slow_key(), Some(&["hub_id".to_string()][..]));

    graph.retry(list);
    let again = graph.next_lookups().remove(0);
    assert_eq!(again.wanted, first.wanted);
    assert_eq!(again.time_limit, Duration::from_secs(60));
    graph.answer(again.id, Answer::Referring(Err(LookupError::TimedOut)));
    assert_eq!(message(&graph, list), "Took longer than 60 seconds.");
}

#[test]
fn a_block_can_fail_on_the_keys_of_its_table() {
    let shop = Shop::usual();
    let mut graph = shop.open_only("orders", "1044 222 paid");
    let first = graph.next_lookups().remove(0);
    graph.answer(first.id, Answer::Relations(Err(LookupError::TimedOut)));
    // The row from the grid stays.
    let parts = graph.blocks()[0].parts();
    assert_eq!(parts[..3], [0, 1, 2].map(Part::Field));
    assert_eq!(parts[3..], [Part::Message, Part::Retry]);
    assert_eq!(graph.blocks()[0].slow_key(), None);
    assert!(graph.next_lookups().is_empty());

    let start = graph.blocks()[0].id;
    graph.retry(start);
    let again = graph.next_lookups();
    assert_eq!(again[0].wanted, first.wanted);
    assert_eq!(again[0].time_limit, Duration::from_secs(60));
    graph.answer(again[0].id, shop.answer(&again[0].wanted));
    shop.settle(&mut graph);
    assert_eq!(graph.blocks().len(), 4);
}

#[test]
fn an_answer_for_something_else_is_a_failure() {
    let mut graph = Shop::usual().open_only("orders", "1044 222 paid");
    let first = graph.next_lookups().remove(0);
    graph.answer(first.id, Answer::Row(Ok(None)));
    assert!(matches!(status(&graph, 0), Status::Failed(_)));
    assert!(graph.next_lookups().is_empty());
}

#[test]
fn a_block_waits_until_it_is_complete() {
    let shop = Shop::usual();
    let mut graph = shop.open_only("orders", "1044 222 paid");
    for _ in 0..2 {
        let lookup = graph.next_lookups().remove(0);
        graph.answer(lookup.id, shop.answer(&lookup.wanted));
    }
    let row = graph
        .next_lookups()
        .into_iter()
        .find(|l| matches!(l.wanted, Wanted::Row { .. }))
        .unwrap();
    graph.answer(row.id, shop.answer(&row.wanted));
    // The keys of the customer table are still on their way.
    assert_eq!(status(&graph, 1), &Status::Loading);
    assert_eq!(graph.blocks()[1].parts(), [Part::Spinner]);
}

/// The rows of a list come first, and only then the keys of its table.
#[test]
fn a_list_without_its_keys_has_no_lines_to_add() {
    let rows: Vec<String> = (1..=20).map(|n| format!("{n} 1")).collect();
    let rows: Vec<&str> = rows.iter().map(String::as_str).collect();
    let shop = Shop::default()
        .table("customer", "id", "id", &["1"])
        .table("orders", "id", "id customer_id", &rows)
        .key("orders", "customer_id", "customer", "id");
    let mut graph = shop.open_only("customer", "1");
    for _ in 0..3 {
        let lookup = graph.next_lookups().remove(0);
        graph.answer(lookup.id, shop.answer(&lookup.wanted));
    }
    let orders = graph.blocks()[1].id;
    let parts = |graph: &RowGraph| graph.block(orders).unwrap().parts();
    assert_eq!(list(&graph, orders).count().as_deref(), Some("20 rows"));
    assert_eq!(parts(&graph), [Part::Spinner]);
    graph.show_more(orders);

    let keys = graph.next_lookups().remove(0);
    assert!(matches!(keys.wanted, Wanted::Relations { .. }));
    graph.answer(keys.id, Answer::Relations(Err(failed("no"))));
    assert_eq!(parts(&graph), [Part::Message, Part::Retry]);
    graph.show_more(orders);

    graph.retry(orders);
    shop.settle(&mut graph);
    let mut expected: Vec<Part> = (0..5).map(Part::Line).collect();
    expected.push(Part::ShowMore);
    assert_eq!(parts(&graph), expected);
}
