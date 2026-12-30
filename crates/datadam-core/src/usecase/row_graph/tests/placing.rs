//! Where blocks and lines go.

use super::growing::{bush, gifts};
use super::*;

const SIZES: Sizes = Sizes {
    width: 260.0,
    header: 30.0,
    line: 20.0,
    message: 44.0,
    padding: 6.0,
    column_gap: 90.0,
    row_gap: 16.0,
    lane: 18.0,
    margin: 40.0,
};

/// Of the block with the tables without rows.
const TEXT_HEIGHT: f32 = 27.0;

fn near(a: f32, b: f32) -> bool {
    (a - b).abs() < 0.05
}

/// What holds for every drawing.
fn check(graph: &RowGraph) -> Layout {
    let layout = layout(graph, &SIZES, |_| TEXT_HEIGHT);
    let blocks = graph.blocks();
    assert_eq!(layout.blocks.len(), blocks.len());
    assert_eq!(layout.links.len(), graph.links().len());
    let rect = |id| layout.blocks[blocks.iter().position(|b| b.id == id).unwrap()];

    for (i, (a, block)) in layout.blocks.iter().zip(blocks).enumerate() {
        let height = match block.content {
            Content::Empty(_) => TEXT_HEIGHT,
            _ => SIZES.block(block),
        };
        assert_eq!((a.width, a.height), (SIZES.width, height));
        assert!(a.x >= SIZES.margin - 0.05 && a.y >= SIZES.margin - 0.05);
        assert!(a.right() <= layout.width - SIZES.margin + 0.05);
        assert!(a.bottom() <= layout.height - SIZES.margin + 0.05);
        for b in &layout.blocks[i + 1..] {
            let beside = a.right() <= b.x || b.right() <= a.x;
            let above = a.bottom() <= b.y + 0.05 || b.bottom() <= a.y + 0.05;
            assert!(beside || above, "{a:?} overlaps {b:?}");
        }
        if let Some(parent) = block.parent.map(rect) {
            match block.side {
                Side::Left => assert!(near(parent.x - a.right(), SIZES.column_gap)),
                Side::Right => assert!(near(a.x - parent.right(), SIZES.column_gap)),
                Side::Start => panic!("the start has no parent"),
            }
        }
        for side in [Side::Left, Side::Right] {
            let children = blocks
                .iter()
                .filter(|b| b.parent == Some(block.id) && b.side == side);
            let rects: Vec<Rect> = children.map(|b| rect(b.id)).collect();
            if let (Some(first), Some(last)) = (rects.first(), rects.last()) {
                assert!(near((first.y + last.bottom()) / 2.0, a.center().y));
            }
        }
    }
    for (i, curve) in layout.links.iter().enumerate() {
        assert!(!layout.links[..i].contains(curve), "a line over another");
    }
    for (link, curve) in graph.links().iter().zip(&layout.links) {
        for (end, point) in [(link.from, curve.from), (link.to, curve.to)] {
            let rect = rect(end.block);
            assert!(near(point.x, rect.x) || near(point.x, rect.right()));
            assert!(point.y > rect.y && point.y < rect.bottom());
            if let Some(line) = end.line {
                let top = rect.y + SIZES.header + line as f32 * SIZES.line;
                assert!(near(point.y, top + SIZES.line / 2.0));
            }
        }
    }
    layout
}

#[test]
fn start_is_between_its_relations() {
    let layout = check(&Shop::usual().open("orders", "1044 222 paid"));
    let [start, customer, lines, empty] = layout.blocks[..] else {
        panic!("four blocks");
    };
    assert!(customer.right() < start.x && start.right() < lines.x);
    assert_eq!(lines.x, empty.x);
    assert!(near(customer.center().y, start.center().y));
    // From the sides that face each other.
    let curve = layout.links[0];
    assert_eq!((curve.from.x, curve.to.x), (start.x, customer.right()));
    assert!(curve.middle.x > customer.right() && curve.middle.x < start.x);
}

#[test]
fn a_lone_block_has_only_the_margin_around_it() {
    let shop = Shop::default().table("setting", "name", "name value", &["a 1"]);
    let layout = check(&shop.open("setting", "a 1"));
    assert_eq!(layout.width, SIZES.width + 2.0 * SIZES.margin);
    assert_eq!(layout.height, layout.blocks[0].height + 2.0 * SIZES.margin);
}

#[test]
fn what_is_opened_goes_further_out_on_its_own_side() {
    let shop = Shop::usual();
    let mut graph = shop.open("orders", "1044 222 paid");
    let customer = id(&graph, "customer 222");
    graph.toggle(customer);
    shop.settle(&mut graph);
    let orders = id(&graph, "[orders]");
    graph.toggle_line(orders, 1);
    shop.settle(&mut graph);
    check(&graph);
    let grown = graph.blocks().iter().filter(|b| b.side == Side::Left);
    assert_eq!(grown.count(), 5);
}

#[test]
fn line_of_a_row_to_itself_is_a_loop() {
    let shop = Shop::default()
        .table("person", "id", "id boss", &["1 1"])
        .key("person", "boss", "person", "id");
    let graph = shop.open("person", "1 1");
    assert_eq!(names(&graph), ["person 1", "[person]"]);
    let own = graph.links().iter().position(|l| l.from == l.to).unwrap();
    let curve = check(&graph).links[own];
    assert!(curve.from.y < curve.to.y);
    assert!(curve.middle.x > curve.from.x);
}

#[test]
fn line_within_the_last_column_has_room_for_its_names() {
    // A line of the order that refers to a product, both opened from a list.
    let shop = Shop::default()
        .table("orders", "id", "id", &["1"])
        .table("item", "id", "id order_id product_id", &["7 1 9"])
        .table("product", "id", "id order_id", &["9 1"])
        .key("item", "order_id", "orders", "id")
        .key("item", "product_id", "product", "id")
        .key("product", "order_id", "orders", "id");
    let mut graph = shop.open("orders", "1");
    let products = id(&graph, "[product]");
    graph.toggle_line(products, 0);
    shop.settle(&mut graph);
    // Without the items that refer to it.
    let product = id(&graph, "product 9");
    graph.toggle(product);
    let items = id(&graph, "[item]");
    graph.toggle_line(items, 0);
    shop.settle(&mut graph);
    let layout = check(&graph);
    let item = id(&graph, "item 7");
    let link = |l: &Link| l.from.block == item && l.to.block == product;
    let curve = layout.links[graph.links().iter().position(link).unwrap()];
    let right = layout.blocks.iter().map(Rect::right).fold(0.0, f32::max);
    assert!(curve.middle.x > right, "it goes around the last column");
    let names = SIZES.column_gap / 2.0;
    assert!(curve.middle.x + names + SIZES.margin <= layout.width);
}

/// Orders with three keys to an address, where 1040 has one for all of them.
fn addresses() -> Shop {
    Shop::default()
        .table("address", "id", "id street", &["443 Mill", "7 Quay"])
        .table("customer", "id", "id name", &["222 Ann"])
        .table(
            "orders",
            "id",
            "id customer_id billing shipping pickup",
            &["1040 222 443 443 443", "1041 222 443 443 7"],
        )
        .key("orders", "customer_id", "customer", "id")
        .key("orders", "billing", "address", "id")
        .key("orders", "shipping", "address", "id")
        .key("orders", "pickup", "address", "id")
}

/// The lines from a row to another: how high they start and end, from where a
/// single line would, sorted by the names of their keys.
fn lanes(graph: &RowGraph, from: &str, to: &str) -> Vec<(String, f32, f32)> {
    let layout = check(graph);
    let (from, to) = (id(graph, from), id(graph, to));
    let middle = |id| {
        let at = graph.blocks().iter().position(|b| b.id == id).unwrap();
        layout.blocks[at].center().y
    };
    let links = graph.links().iter().zip(&layout.links);
    let between = links.filter(|(l, _)| l.from.block == from && l.to.block == to);
    let lane = |(link, curve): (&Link, &Curve)| {
        let (start, end) = (curve.from.y - middle(from), curve.to.y - middle(to));
        (link.columns.join(" "), start, end)
    };
    let mut lanes: Vec<_> = between.map(lane).collect();
    lanes.sort_by(|a, b| a.0.cmp(&b.0));
    lanes
}

fn lane(name: &str, at: f32) -> (String, f32, f32) {
    (name.into(), at, at)
}

#[test]
fn keys_to_the_same_row_run_beside_each_other() {
    let shop = addresses();
    let three = [
        lane("billing", -18.0),
        lane("pickup", 0.0),
        lane("shipping", 18.0),
    ];
    let mut graph = shop.open("orders", "1040 222 443 443 443");
    assert_eq!(lanes(&graph, "orders 1040", "address 443"), three);
    // One line stays where it was.
    let one = [lane("customer_id", 0.0)];
    assert_eq!(lanes(&graph, "orders 1040", "customer 222"), one);

    // From a row that was opened from a list.
    graph.toggle(id(&graph, "customer 222"));
    shop.settle(&mut graph);
    let orders = graph.blocks().iter().find(|b| {
        let of_customer = graph.block(b.parent.unwrap_or(b.id)).unwrap();
        b.table == "orders" && of_customer.table == "customer"
    });
    let orders = orders.unwrap().id;
    graph.toggle_line(orders, 1);
    shop.settle(&mut graph);
    let two = [lane("billing", -9.0), lane("shipping", 9.0)];
    assert_eq!(lanes(&graph, "orders 1041", "address 443"), two);
    assert_eq!(lanes(&graph, "orders 1040", "address 443"), three);

    // The other way around: what refers to the address the drawing starts from.
    let mut graph = shop.open("address", "443 Mill");
    let list = graph.blocks()[1].id;
    graph.toggle_line(list, 0);
    shop.settle(&mut graph);
    assert_eq!(lanes(&graph, "orders 1040", "address 443").len(), 2);
}

#[test]
fn lines_of_a_row_to_itself_are_apart() {
    let shop = Shop::default()
        .table("person", "id", "id boss coach", &["1 1 1"])
        .key("person", "boss", "person", "id")
        .key("person", "coach", "person", "id");
    let graph = shop.open("person", "1 1 1");
    let loops = lanes(&graph, "person 1", "person 1");
    let [(_, boss_from, boss_to), (_, coach_from, coach_to)] = loops[..] else {
        panic!("{loops:?}");
    };
    assert!(boss_from < boss_to && coach_from < coach_to, "{loops:?}");
    assert!(boss_to < coach_from, "{loops:?}");
    let apart = (coach_from + coach_to - boss_from - boss_to) / 2.0;
    assert!(apart >= SIZES.lane, "{loops:?}");
    assert!(near(boss_from, -coach_to) && near(boss_to, -coach_from));
}

#[test]
fn two_hundred_blocks_of_mixed_heights_do_not_overlap() {
    let shop = bush();
    let first = shop.tables[0].3[0].clone();
    let mut graph = shop.open("t", &first);
    for n in 1..20 {
        if graph.is_full() {
            break;
        }
        let block = id(&graph, &format!("t {n}"));
        graph.toggle(block);
        shop.settle(&mut graph);
        check(&graph);
    }
    assert_eq!(graph.blocks().len(), MAX_BLOCKS);
    let ids: Vec<BlockId> = graph.blocks().iter().map(|b| b.id).collect();
    for id in ids.into_iter().step_by(3) {
        graph.show_columns(id, true);
    }
    let layout = check(&graph);
    let mut heights: Vec<u32> = layout.blocks.iter().map(|r| r.height as u32).collect();
    heights.sort_unstable();
    heights.dedup();
    assert!(heights.len() > 2, "{heights:?}");
}

#[test]
fn positions_do_not_depend_on_the_order_of_the_answers() {
    let shop = Shop::usual()
        .table("review", "id", "id order_id", &["1 1044", "2 1044"])
        .key("review", "order_id", "orders", "id");
    let open = |last_first: bool| {
        let mut graph = shop.open_only("orders", "1044 222 paid");
        let mut out = graph.next_lookups();
        while !out.is_empty() {
            let next = if last_first { out.len() - 1 } else { 0 };
            let lookup = out.remove(next);
            graph.answer(lookup.id, shop.answer(&lookup.wanted));
            out.extend(graph.next_lookups());
            check(&graph);
        }
        (names(&graph), check(&graph))
    };
    assert_eq!(open(true), open(false));
}

/// Clicks everywhere while answers come in any order, some of them failures.
#[test]
fn any_clicks_and_answers_keep_the_rules() {
    let shop = gifts()
        .table(
            "person",
            "id",
            "id boss order_id",
            &["1 1 1044", "5 1 1045", "6 5 1044"],
        )
        .key("person", "boss", "person", "id")
        .key("person", "order_id", "orders", "id");
    for seed in 1..60_u64 {
        let mut state = seed;
        let mut pick = |below: usize| {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (state >> 33) as usize % below
        };
        let mut graph = shop.open_only("orders", "1044 222 paid");
        let mut out = Vec::new();
        for _ in 0..80 {
            out.extend(graph.next_lookups());
            assert!(out.len() <= 4);
            let block = graph.blocks()[pick(graph.blocks().len())].id;
            match pick(8) {
                0 | 1 => graph.toggle(block),
                2 | 3 => {
                    let to = graph.toggle_line(block, pick(3));
                    assert!(to.is_none_or(|to| graph.block(to).is_some()));
                }
                4 => graph.retry(block),
                _ if out.is_empty() => {}
                n => {
                    let lookup: Lookup = out.swap_remove(pick(out.len()));
                    let timed_out = Err(LookupError::TimedOut);
                    let answer = match shop.answer(&lookup.wanted) {
                        Answer::Referring(_) if n == 5 => Answer::Referring(timed_out),
                        answer => answer,
                    };
                    graph.answer(lookup.id, answer);
                }
            }
            check(&graph);
            let mut rows: Vec<String> = names(&graph);
            rows.retain(|n| !n.starts_with(['[', '(']) && !n.ends_with(' '));
            let shown = rows.len();
            rows.sort();
            rows.dedup();
            assert_eq!(rows.len(), shown, "a row is there twice, seed {seed}");
            for (i, link) in graph.links().iter().enumerate() {
                assert!(
                    !graph.links()[..i].contains(link),
                    "{link:?} twice, seed {seed}"
                );
            }
        }
        for lookup in out {
            graph.answer(lookup.id, shop.answer(&lookup.wanted));
        }
        shop.settle(&mut graph);
        let waiting = graph
            .blocks()
            .iter()
            .filter(|b| b.status == Status::Loading);
        assert_eq!(waiting.count(), 0, "seed {seed}");
    }
}
