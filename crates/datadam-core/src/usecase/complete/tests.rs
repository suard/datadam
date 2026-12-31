use std::collections::HashMap;
use std::time::{Duration, Instant};

use super::*;
use crate::domain::{ForeignKey, TableColumn, TableInfo, TableKind};

fn table(name: &str) -> TableInfo {
    TableInfo {
        name: name.into(),
        kind: TableKind::Table,
        engine: None,
        rows_estimate: Some(1234),
        comment: String::new(),
    }
}

fn key(table: &str, column: &str, ref_table: &str) -> ForeignKey {
    ForeignKey {
        name: format!("fk_{table}_{column}"),
        table: table.into(),
        columns: vec![column.into()],
        ref_database: "shop".into(),
        ref_table: ref_table.into(),
        ref_columns: vec!["id".into()],
    }
}

fn schema(tables: &[(&str, &str)], keys: Vec<ForeignKey>) -> Schema {
    let columns = tables.iter().flat_map(|(table, columns)| {
        columns.split(' ').map(|c| TableColumn {
            table: (*table).into(),
            name: c.replace('+', " "),
            column_type: "int".into(),
            nullable: false,
            primary: c == "id",
            comment: String::new(),
        })
    });
    Schema::new(
        tables.iter().map(|(t, _)| table(t)).collect(),
        columns.collect(),
        keys,
    )
}

fn shop() -> HashMap<&'static str, Schema> {
    let shop = schema(
        &[
            ("customers", "id name email country_code createdAt"),
            ("orders", "id customer_id status total order"),
            ("order_lines", "id order_id product_id amount"),
            ("products", "id title price first+name"),
            ("log", "at message"),
        ],
        vec![
            key("orders", "customer_id", "customers"),
            key("order_lines", "order_id", "orders"),
            key("order_lines", "product_id", "products"),
        ],
    );
    let stock = schema(&[("shelves", "id room")], Vec::new());
    HashMap::from([("shop", shop), ("stock", stock)])
}

fn asked(forced: bool) -> Asked {
    if forced { Asked::Now } else { Asked::No }
}

fn ask(dialect: Dialect, marked: &str, forced: bool) -> Option<Completion> {
    let caret = marked.find('|').expect("a | for the caret");
    let text = marked.replacen('|', "", 1);
    let schemas = shop();
    let databases: Vec<String> = ["archive", "shop", "stock"].map(String::from).into();
    let schemas = &schemas;
    let names = Names {
        databases: &databases,
        default: Some("shop"),
        schema: &|name| schemas.get(name),
        used: &|_| 0,
    };
    complete(dialect, &text, caret, &names, asked(forced))
}

/// What is suggested, by what it inserts.
fn all(dialect: Dialect, marked: &str) -> Vec<String> {
    let found = ask(dialect, marked, true).unwrap_or_default();
    found.items.into_iter().map(|s| s.insert).collect()
}

fn first(dialect: Dialect, marked: &str, n: usize) -> Vec<String> {
    let mut all = all(dialect, marked);
    all.truncate(n);
    all
}

/// Checks in both dialects that these come first.
#[track_caller]
fn starts(marked: &str, expected: &[&str]) {
    for dialect in [Dialect::MySql, Dialect::Postgres] {
        let found = first(dialect, marked, expected.len());
        assert_eq!(found, expected, "{dialect:?}: {marked}");
    }
}

#[track_caller]
fn has(marked: &str, wanted: &[&str], unwanted: &[&str]) {
    for dialect in [Dialect::MySql, Dialect::Postgres] {
        let found = all(dialect, marked);
        for w in wanted {
            assert!(
                found.iter().any(|f| f == w),
                "{dialect:?}: {marked}: no {w}: {found:?}"
            );
        }
        for w in unwanted {
            assert!(
                !found.iter().any(|f| f == w),
                "{dialect:?}: {marked}: has {w}"
            );
        }
    }
}

#[track_caller]
fn nothing(marked: &str) {
    for dialect in [Dialect::MySql, Dialect::Postgres] {
        let found = all(dialect, marked);
        assert!(found.is_empty(), "{dialect:?}: {marked}: {found:?}");
    }
}

#[test]
fn a_statement_starts_with_a_verb() {
    starts("SEL|", &["SELECT"]);
    starts("sel|", &["SELECT"]);
    starts("select 1; upd|", &["update"]);
    starts("EXPLAIN SEL|", &["SELECT"]);
    starts("WITH a AS (SELECT 1) S|", &["SELECT"]);
    has("SELECT 1 UNION |", &["SELECT", "ALL"], &["UPDATE"]);
}

#[test]
fn tables_where_a_table_has_to_be() {
    starts("SELECT * FROM cu|", &["customers"]);
    starts("SELECT * FROM ol|", &["order_lines"]);
    starts("SELECT * FROM log, cu|", &["customers"]);
    starts("UPDATE ord|", &["orders", "order_lines"]);
    starts("INSERT INTO pro|", &["products"]);
    starts("DELETE FROM pro|", &["products"]);
    starts("DROP TABLE pro|", &["products"]);
    starts("ALTER TABLE pro|", &["products"]);
    starts("TRUNCATE TABLE pro|", &["products"]);
    starts("TRUNCATE pro|", &["products"]);
    starts("CREATE INDEX i ON pro|", &["products"]);
    starts("CREATE TABLE x (a int REFERENCES pro|)", &["products"]);
    starts("SELECT * FROM | WHERE id = 1", &["customers"]);
    starts("SELECT * FROM customers| c", &["customers"]);
    has("SELECT * FROM |", &["customers", "stock"], &["id", "WHERE"]);
}

#[test]
fn tables_of_another_database() {
    starts("SELECT * FROM stock.|", &["shelves"]);
    starts("SELECT * FROM stock.shelves s WHERE s.r|", &["room"]);
    starts("SELECT * FROM stock.shelves WHERE r|", &["room"]);
    starts("SELECT stock.shelves.r|", &["room"]);
    let found = ask(Dialect::MySql, "SELECT * FROM archive.|", false).unwrap();
    assert_eq!(found.wanted, ["archive"]);
}

#[test]
fn columns_of_the_tables_in_the_query() {
    starts("SELECT | FROM customers", &["id", "name", "email"]);
    starts("SELECT em| FROM customers", &["email"]);
    starts("SELECT count(em| FROM customers", &["email"]);
    starts("SELECT * FROM customers WHERE em|", &["email"]);
    starts("SELECT * FROM customers WHERE (id = 1 OR em|", &["email"]);
    starts("SELECT * FROM customers GROUP BY em|", &["email"]);
    starts("SELECT * FROM customers ORDER BY id, em|", &["email"]);
    starts("UPDATE customers SET name = em|", &["email"]);
    starts("DELETE FROM customers WHERE em|", &["email"]);
    starts("SELECT * FROM customers WHERE id IN (em|)", &["email"]);
    has("SELECT |", &["CASE"], &["message2"]);
}

#[test]
fn without_a_table_columns_come_only_when_asked_for() {
    let found = ask(Dialect::MySql, "SELECT ema|", false);
    assert!(found.is_none(), "{found:?}");
    starts("SELECT ema|", &["email"]);
}

#[test]
fn columns_after_a_dot() {
    starts("SELECT c.| FROM customers c", &["id", "name", "email"]);
    starts("SELECT c.na| FROM customers AS c", &["name"]);
    starts("SELECT customers.na| FROM customers", &["name"]);
    starts(
        "SELECT * FROM customers c JOIN orders o ON o.st|",
        &["status"],
    );
    has(
        "SELECT c.| FROM customers c",
        &["*"],
        &["status", "COUNT()"],
    );
    has("SELECT * FROM customers c WHERE c.|", &["id"], &["*"]);
    // Not in the query yet.
    starts("SELECT products.t|", &["title"]);
    nothing("SELECT x.| FROM customers c");
    nothing("SELECT 1::|");
}

#[test]
fn a_column_of_two_tables_gets_its_table() {
    let joined = "FROM customers c JOIN orders o ON true";
    has(
        &format!("SELECT | {joined}"),
        &["c.id", "o.id", "name", "status"],
        &["id", "c.name"],
    );
}

#[test]
fn names_get_quotes_when_they_need_them() {
    assert_eq!(
        first(Dialect::MySql, "SELECT ord| FROM orders", 1),
        ["`order`"]
    );
    assert_eq!(
        first(Dialect::Postgres, "SELECT ord| FROM orders", 1),
        ["\"order\""]
    );
    assert_eq!(
        first(Dialect::Postgres, "SELECT cre| FROM customers", 1),
        ["\"createdAt\""]
    );
    assert_eq!(
        first(Dialect::MySql, "SELECT cre| FROM customers", 1),
        ["createdAt"]
    );
    assert_eq!(
        first(Dialect::MySql, "SELECT `na| FROM customers", 5),
        ["`name`"]
    );
    assert_eq!(
        first(Dialect::Postgres, "SELECT \"first n|\" FROM products", 5),
        ["\"first name\""]
    );
}

#[test]
fn a_join_starts_with_related_tables() {
    starts(
        "SELECT * FROM orders o JOIN |",
        &["customers", "order_lines"],
    );
    starts(
        "SELECT * FROM products p LEFT JOIN o|",
        &["order_lines", "orders"],
    );
    let found = ask(Dialect::MySql, "SELECT * FROM orders o JOIN |", false).unwrap();
    assert!(found.opens);
    assert_eq!(found.items[0].detail, "via customer_id");
    let found = ask(Dialect::MySql, "SELECT * FROM log JOIN |", false).unwrap();
    assert!(!found.opens);
}

#[test]
fn on_gives_the_whole_condition() {
    starts(
        "SELECT * FROM orders o JOIN customers c ON |",
        &["c.id = o.customer_id"],
    );
    starts(
        "SELECT * FROM customers JOIN orders ON |",
        &["orders.customer_id = customers.id"],
    );
    starts(
        "SELECT * FROM customers c JOIN orders o ON o.customer_id = |",
        &["c.id"],
    );
    starts(
        "SELECT * FROM orders o JOIN order_lines l ON | JOIN products p ON true",
        &["l.order_id = o.id"],
    );
    let found = ask(
        Dialect::MySql,
        "SELECT * FROM orders o JOIN customers c ON |",
        false,
    );
    assert!(found.unwrap().opens);
    // A condition is not a name to look for with letters that are far apart.
    starts(
        "SELECT * FROM orders o JOIN customers c ON o.st|",
        &["status"],
    );
}

#[test]
fn using_gives_the_columns_of_both() {
    for dialect in [Dialect::MySql, Dialect::Postgres] {
        let marked = "SELECT * FROM orders JOIN customers USING (|)";
        assert_eq!(all(dialect, marked), ["id"]);
    }
}

#[test]
fn an_insert_gives_the_columns_that_are_left() {
    starts("INSERT INTO customers (|", &["id", "name", "email"]);
    starts(
        "INSERT INTO customers (id, |) VALUES (1)",
        &["name", "email"],
    );
    has(
        "INSERT INTO customers (id) VALUES (|",
        &["NULL", "NOW()"],
        &["name"],
    );
    starts(
        "INSERT INTO customers (id) SELECT | FROM orders",
        &["id", "customer_id"],
    );
    has("INSERT INTO customers |", &["VALUES", "SELECT"], &["id"]);
}

#[test]
fn set_gives_the_columns_that_are_left() {
    starts("UPDATE customers SET |", &["id", "name"]);
    starts("UPDATE customers SET id = 1, |", &["name", "email"]);
    has("UPDATE customers SET id = 1 |", &["WHERE"], &["name"]);
    assert_eq!(
        first(
            Dialect::MySql,
            "INSERT INTO log (at) VALUES (1) ON DUPLICATE KEY UPDATE |",
            2
        ),
        ["at", "message"]
    );
    let pg = |marked: &str| first(Dialect::Postgres, marked, 2);
    assert_eq!(
        pg("INSERT INTO log (at) VALUES (1) ON CONFLICT (|"),
        ["at", "message"]
    );
    let update = "INSERT INTO log (at) VALUES (1) ON CONFLICT (at) DO UPDATE SET";
    assert_eq!(pg(&format!("{update} |")), ["at", "message"]);
    assert_eq!(pg(&format!("{update} at = excluded.|")), ["at", "message"]);
}

#[test]
fn a_subquery_sees_its_own_tables_first() {
    let query = "SELECT * FROM customers c WHERE EXISTS (SELECT 1 FROM orders o WHERE |)";
    starts(query, &["id", "customer_id", "status"]);
    has(query, &["c.id", "c.email"], &["email"]);
    // Next to it in the same FROM is something else.
    has(
        "SELECT * FROM customers c JOIN (SELECT | FROM orders) o ON true",
        &["status"],
        &["c.email", "email"],
    );
    has(
        "SELECT * FROM customers c JOIN LATERAL (SELECT | FROM orders) o ON true",
        &["status", "c.email"],
        &[],
    );
    has(
        "SELECT status FROM orders UNION SELECT | FROM log",
        &["at"],
        &["status"],
    );
}

#[test]
fn a_subquery_gives_what_it_selects() {
    let sub = "(SELECT id, total * 2 AS twice, count(*) n, o.status FROM orders o) x";
    for dialect in [Dialect::MySql, Dialect::Postgres] {
        let found = all(dialect, &format!("SELECT x.| FROM {sub}"));
        assert_eq!(found, ["id", "twice", "n", "status", "*"]);
    }
    starts(
        "SELECT x.| FROM (SELECT * FROM customers) x",
        &["id", "name", "email"],
    );
    starts(
        "SELECT v.| FROM (VALUES (1, 2)) v (one, two)",
        &["one", "two"],
    );
    starts(
        "SELECT j.| FROM (customers c JOIN orders j ON true)",
        &["id", "customer_id"],
    );
}

#[test]
fn a_cte_is_a_table() {
    let cte = "WITH big AS (SELECT id, total FROM orders), two (a, b) AS (SELECT * FROM big)";
    starts(&format!("{cte} SELECT * FROM bi|"), &["big"]);
    starts(&format!("{cte} SELECT | FROM big"), &["id", "total"]);
    starts(&format!("{cte} SELECT t.| FROM two t"), &["a", "b"]);
    starts("WITH big AS (SELECT 1), x AS (SELECT * FROM bi|)", &["big"]);
    has(
        "WITH big AS (SELECT * FROM |) SELECT 1",
        &["customers"],
        &["big"],
    );
    has(
        "WITH RECURSIVE big AS (SELECT * FROM |) SELECT 1",
        &["big"],
        &[],
    );
    // Goes round without end.
    let _ = all(
        Dialect::MySql,
        "WITH RECURSIVE a AS (SELECT * FROM a) SELECT a.| FROM a",
    );
}

#[test]
fn a_select_list_names_things_for_later() {
    starts(
        "SELECT count(*) AS how_many FROM orders ORDER BY how|",
        &["how_many"],
    );
    has(
        "SELECT id AS key_id FROM orders WHERE |",
        &["id"],
        &["key_id"],
    );
}

#[test]
fn words_that_fit_the_place() {
    starts("SELECT * FROM customers WH|", &["WHERE"]);
    starts("SELECT * FROM customers c le|", &["LEFT JOIN"]);
    starts("SELECT * FROM customers WHERE id = 1 GR|", &["GROUP BY"]);
    starts(
        "SELECT * FROM customers WHERE id IS |",
        &["NULL", "NOT NULL"],
    );
    starts("SELECT * FROM customers ORDER |", &["BY"]);
    starts("SELECT * FROM customers ORDER BY id |", &["DESC", "ASC"]);
    starts("SELECT id F|", &["FROM"]);
    starts("SELECT * F|", &["FROM"]);
    starts("SELECT * FROM customers LEFT |", &["JOIN"]);
    starts("SELECT sum(id) OVER (|", &["PARTITION BY", "ORDER BY"]);
    has("SELECT id | FROM customers", &["AS", "IS NULL"], &["name"]);
    has("SELECT DISTINCT IS |", &["NULL"], &["LIKE"]);
    has(
        "SELECT * FROM customers WHERE id NOT |",
        &["IN", "LIKE"],
        &["id"],
    );
    has(
        "SELECT * FROM customers WHERE NOT |",
        &["id", "EXISTS"],
        &["IN"],
    );
    has("SELECT * FROM customers WHERE id * |", &["name"], &["AND"]);
}

#[test]
fn keywords_follow_the_case_of_the_last_one() {
    starts("select * from customers wh|", &["where"]);
    starts("select * FROM customers wh|", &["WHERE"]);
    starts("select cou| from log", &["count()"]);
}

#[test]
fn a_function_gets_parentheses_with_the_caret_in_them() {
    let one = |marked| ask(Dialect::MySql, marked, false).unwrap().items.remove(0);
    let count = one("SELECT COU|");
    assert_eq!((count.insert.as_str(), count.caret_back), ("COUNT()", 1));
    let now = one("SELECT NO| FROM log");
    assert_eq!((now.insert.as_str(), now.caret_back), ("NOW()", 0));
    let there = one("SELECT COU|(1)");
    assert_eq!((there.insert.as_str(), there.caret_back), ("COUNT", 0));
}

#[test]
fn a_dialect_has_its_own_words_and_functions() {
    assert!(all(Dialect::Postgres, "SELECT string_a|").contains(&"STRING_AGG()".into()));
    assert!(all(Dialect::MySql, "SELECT string_a|").is_empty());
    assert!(all(Dialect::MySql, "SELECT group_c|").contains(&"GROUP_CONCAT()".into()));
    let ilike = "SELECT * FROM log WHERE message il|";
    assert_eq!(first(Dialect::Postgres, ilike, 1), ["ILIKE"]);
    assert!(all(Dialect::MySql, ilike).is_empty());
}

#[test]
fn nothing_where_a_name_is_made_up() {
    nothing("SELECT id AS n| FROM customers");
    nothing("WITH na|");
    nothing("SELECT * FROM customers LIMIT |");
    nothing("SELECT 'cust|' FROM customers");
    nothing("SELECT 1 -- cust|");
    // One letter is an alias as far as we know.
    assert!(ask(Dialect::MySql, "SELECT * FROM orders o|", false).is_none());
    assert!(ask(Dialect::MySql, "SELECT * FROM orders wh|", false).is_some());
}

#[test]
fn a_finished_word_does_not_open_the_list() {
    let found = ask(Dialect::MySql, "SELECT message| FROM log", false).unwrap();
    assert!(!found.opens);
    let found = ask(Dialect::MySql, "SELECT id| FROM orders", false).unwrap();
    assert!(found.opens, "customer_id is there too");
}

#[test]
fn an_alias_does_not_go_before_the_columns_that_start_with_it() {
    let marked = "SELECT * FROM customers c JOIN orders o ON true WHERE c|";
    starts(marked, &["country_code"]);
    has(marked, &["c"], &[]);
}

#[test]
fn says_what_it_replaces() {
    let found = ask(Dialect::MySql, "SELECT ema|xx FROM customers", false).unwrap();
    assert_eq!((found.word, found.typed.as_str()), (7..12, "ema"));
}

#[test]
fn what_was_used_before_goes_up() {
    let schemas = shop();
    let names = Names {
        databases: &[],
        default: Some("shop"),
        schema: &|name| schemas.get(name),
        used: &|name| u32::from(name == "email"),
    };
    let text = "SELECT  FROM customers";
    let found = complete(Dialect::MySql, text, 7, &names, Asked::Now).unwrap();
    assert_eq!(found.items[0].label, "email");
}

#[test]
fn other_alter_and_conflict_words() {
    starts("ALTER TABLE products DROP COLUMN ti|", &["title"]);
    starts("ALTER TABLE products DROP CO|", &["COLUMN", "CONSTRAINT"]);
    starts("ALTER TABLE products DROP ti|", &["title"]);
    has("ALTER TABLE products |", &["ADD COLUMN"], &["title"]);
    starts("CREATE INDEX i ON products (ti|", &["title"]);
    starts(
        "CREATE TABLE x (a int REFERENCES products (ti|))",
        &["title"],
    );
    starts("CREATE VIEW v AS SEL|", &["SELECT"]);
}

/// Everything someone types passes through half written SQL.
#[test]
fn broken_sql_never_panics() {
    let queries = [
        "WITH a (x, y) AS (SELECT id, (SELECT max(id) FROM orders) FROM customers c), b AS \
         (SELECT * FROM a) SELECT a.x, `b`.\"y\", count(*) n, t.* FROM a JOIN b USING (x) LEFT \
         JOIN LATERAL (SELECT * FROM stock.shelves) t ON t.id = a.x AND a.y::text = 'é' WHERE x \
         IN (1, 2) GROUP BY 1 HAVING n > 1 UNION ALL (SELECT 1) ORDER BY n DESC LIMIT 10;",
        "INSERT INTO shop.orders AS o (id, total) VALUES (1, 'a'), (2, $$b$$) ON DUPLICATE KEY \
         UPDATE id = VALUES(id), total = 1 ON CONFLICT (id) DO UPDATE SET id = excluded.id \
         RETURNING *",
        "UPDATE orders o JOIN customers c ON o.customer_id = c.id SET o.total = é.`ü`, c.id = @x",
        "DELETE o FROM orders o USING customers -- x\n WHERE /* y */ o.id = (((1)))) AND ((",
        "ALTER TABLE a ADD COLUMN b int REFERENCES c (d), DROP COLUMN e; CREATE INDEX i ON a (b)",
        "SELECT EXTRACT(year FROM at), CAST(at AS date) FROM (a JOIN (b, c)) WHERE a IS DISTINCT \
         FROM b",
    ];
    for dialect in [Dialect::MySql, Dialect::Postgres] {
        for query in queries {
            let at: Vec<usize> = query.char_indices().map(|(i, _)| i).collect();
            for from in at.iter().step_by(17) {
                for caret in at.iter().filter(|c| *c >= from) {
                    let whole = format!("{}|{}", &query[*from..*caret], &query[*caret..]);
                    check(dialect, &whole);
                    if caret % 5 == 0 {
                        check(dialect, &format!("{}|", &query[*from..*caret]));
                    }
                }
            }
        }
    }
    let deep = format!("SELECT {}|", "(".repeat(3000));
    check(Dialect::MySql, &deep);
    check(
        Dialect::MySql,
        &format!("SELECT * FROM {}|", "(".repeat(3000)),
    );
    check(
        Dialect::MySql,
        &format!("SELECT * FROM {}a|", "(SELECT * FROM ".repeat(1000)),
    );
}

fn check(dialect: Dialect, marked: &str) {
    let Some(found) = ask_cached(dialect, marked, Asked::Now) else {
        // Asking only ever adds something.
        let found = ask_cached(dialect, marked, Asked::No);
        assert!(found.is_none(), "{dialect:?}: {marked}: {found:?}");
        return;
    };
    for item in &found.items {
        assert!(item.caret_back <= item.insert.len());
        for part in &item.matched {
            assert!(item.label.get(part.clone()).is_some(), "{marked}: {item:?}");
        }
    }
}

fn ask_cached(dialect: Dialect, marked: &str, asked: Asked) -> Option<Completion> {
    thread_local! {
        static SHOP: HashMap<&'static str, Schema> = shop();
    }
    let caret = marked.find('|')?;
    let text = marked.replacen('|', "", 1);
    SHOP.with(|schemas| {
        // The names live as long as this call, and nothing of them is given back.
        let databases = ["shop".to_string(), "stock".to_string()];
        let copy = schemas.clone();
        let names = Names {
            databases: &databases,
            default: Some("shop"),
            schema: &|name| copy.get(name),
            used: &|_| 0,
        };
        complete(dialect, &text, caret, &names, asked)
    })
}

#[test]
fn asking_counts_for_one_word() {
    let of = |asked| {
        let schemas = shop();
        let names = Names {
            databases: &[],
            default: Some("shop"),
            schema: &|name| schemas.get(name),
            used: &|_| 0,
        };
        complete(Dialect::MySql, "SELECT id, ema", 14, &names, asked)
    };
    let found = of(Asked::Now).expect("the columns of all tables");
    assert_eq!(found.word.start, 11);
    assert_eq!(of(Asked::ForWordAt(11)), Some(found));
    assert_eq!(of(Asked::ForWordAt(7)), None);
    assert_eq!(of(Asked::No), None);
}

/// A `SELECT *` of a `SELECT *` doubles the columns every time.
#[test]
fn a_query_that_explodes_stays_small() {
    let mut query = "WITH c0 AS (SELECT * FROM customers)".to_string();
    for i in 1..60 {
        query += &format!(", c{i} AS (SELECT * FROM c{0} a, c{0} b)", i - 1);
    }
    let started = Instant::now();
    let _ = all(Dialect::MySql, &format!("{query} SELECT x.| FROM c59 x"));
    assert!(started.elapsed() < Duration::from_secs(5));
}

/// It runs on every key, on the thread that draws the window. The limit is wide
/// for slow machines and builds without optimization; run it with `--release
/// --nocapture` for the real number.
#[test]
fn fast_enough_for_every_key() {
    let mut tables = Vec::new();
    let mut columns = Vec::new();
    let mut keys = Vec::new();
    for t in 0..2_000 {
        let name = format!("table_{t}_with_a_name");
        for c in 0..20 {
            columns.push(TableColumn {
                table: name.clone(),
                name: format!("column_{c}_of_{t}"),
                column_type: "varchar(255)".into(),
                nullable: true,
                primary: c == 0,
                comment: "Something about it".into(),
            });
        }
        keys.push(key(
            &name,
            &format!("column_1_of_{t}"),
            "table_1_with_a_name",
        ));
        tables.push(table(&name));
    }
    let big = Schema::new(tables, columns, keys);
    let databases = ["shop".to_string()];
    let names = Names {
        databases: &databases,
        default: Some("shop"),
        schema: &|_| Some(&big),
        used: &|_| 0,
    };
    let line = "SELECT a.column_1_of_1, 'text' FROM table_1_with_a_name a WHERE a.column_2 = 5;\n";
    let script = line.repeat(1_000);
    let query = "SELECT * FROM table_5_with_a_name x JOIN table_1_with_a_name y ON ";
    for (typed, forced) in [("", false), ("c", false), ("co", true)] {
        let text = format!("{script}{query}{typed}\n;{script}");
        let caret = script.len() + query.len() + typed.len();
        let mut best = Duration::MAX;
        for _ in 0..10 {
            let started = Instant::now();
            complete(Dialect::MySql, &text, caret, &names, asked(forced));
            best = best.min(started.elapsed());
        }
        println!("{typed:?}: {best:?}");
        assert!(best < Duration::from_millis(500), "{best:?}");
    }
    let started = Instant::now();
    complete(Dialect::MySql, "SELECT co", 9, &names, Asked::Now);
    println!("all columns: {:?}", started.elapsed());
    let started = Instant::now();
    complete(Dialect::MySql, "SELECT * FROM t", 15, &names, Asked::No);
    println!("all tables: {:?}", started.elapsed());
}

#[test]
fn a_query_in_parentheses_comes_first_where_it_is_likely() {
    starts("SELECT * FROM orders WHERE customer_id IN (|", &["SELECT"]);
    starts(
        "SELECT * FROM orders WHERE customer_id IN (s|",
        &["SELECT", "status"],
    );
    starts("SELECT * FROM (|", &["SELECT", "customers"]);
    starts("SELECT * FROM orders WHERE EXISTS (|", &["SELECT", "WITH"]);
    starts("SELECT count(s|) FROM orders", &["status"]);
}

#[test]
fn nothing_gets_in_the_way_of_an_alias() {
    let ask = |marked| ask(Dialect::MySql, marked, false);
    assert!(ask("SELECT name n| FROM customers").is_none());
    assert!(ask("SELECT name f| customers").is_some_and(|c| c.opens));
    assert!(ask("SELECT name no| FROM customers").is_some());
}

#[test]
fn the_likeliest_word_is_first() {
    starts("DELETE FROM orders |", &["WHERE"]);
    starts("UPDATE orders |", &["SET"]);
    assert_eq!(first(Dialect::MySql, "CREATE TABLE t (id in|", 1), ["INT"]);
    starts(
        "SELECT status, count(*) AS how_many FROM orders GROUP BY status HAVING |",
        &["how_many"],
    );
    has("WITH x AS (SELECT 1) |", &["SELECT", "UPDATE"], &["SHOW"]);
    has("EXPLAIN |", &["SELECT"], &["SHOW"]);
}

#[test]
fn nothing_is_there_twice() {
    let marked = "SELECT * FROM orders o, customers c WHERE o.customer_id = |";
    let found = all(Dialect::MySql, marked);
    assert_eq!(found.iter().filter(|f| *f == "c.id").count(), 1);
    assert_eq!(found[0], "c.id");
}

#[test]
fn names_without_a_database_are_in_the_chosen_or_the_current_one() {
    let of = |dialect, chosen: Option<&str>, current: Option<&str>| {
        default_database(dialect, chosen.map(Into::into), current.map(Into::into))
    };
    for dialect in [Dialect::MySql, Dialect::Postgres] {
        let chosen = of(dialect, Some("shop"), Some("stock"));
        assert_eq!(chosen.as_deref(), Some("shop"), "{dialect:?}");
    }
    let current = of(Dialect::MySql, None, Some("stock"));
    assert_eq!(current.as_deref(), Some("stock"));
    assert_eq!(of(Dialect::MySql, None, Some("")), None);
    assert_eq!(of(Dialect::MySql, None, None), None);
    for current in [None, Some("stock")] {
        let public = of(Dialect::Postgres, None, current);
        assert_eq!(public.as_deref(), Some("public"));
    }
}

fn in_clause(dialect: Dialect, clause: TableClause, marked: &str) -> Completion {
    ask_in_clause(dialect, clause, marked, Asked::Now).unwrap_or_default()
}

fn ask_in_clause(
    dialect: Dialect,
    clause: TableClause,
    marked: &str,
    asked: Asked,
) -> Option<Completion> {
    let caret = marked.find('|').expect("a | for the caret");
    let text = marked.replacen('|', "", 1);
    let schemas = shop();
    let schemas = &schemas;
    let names = Names {
        databases: &[],
        default: Some("shop"),
        schema: &|name| schemas.get(name),
        used: &|_| 0,
    };
    let table = ("shop", "orders");
    complete_clause(dialect, table, clause, &text, caret, &names, asked)
}

#[test]
fn a_clause_on_its_own_knows_its_table() {
    for dialect in [Dialect::MySql, Dialect::Postgres] {
        let found = in_clause(dialect, TableClause::Where, "é = 1 AND sta| = 2");
        assert_eq!(found.items[0].insert, "status", "{dialect:?}");
        assert_eq!((found.word, found.typed.as_str()), (11..14, "sta"));
        let found = in_clause(dialect, TableClause::OrderBy, "|");
        let has = |name| found.items.iter().any(|s| s.insert == name);
        assert!(has("total") && has("customer_id"));
        assert!(!has("email"), "of another table");
        // Quoted where the dialect needs it.
        assert!(has(&dialect.quote_ident("order")));
    }
}

#[test]
fn asking_in_a_clause_counts_for_the_word_in_that_clause() {
    let of = |asked| ask_in_clause(Dialect::MySql, TableClause::Where, "id = 1 |", asked);
    let opens = |asked| of(asked).is_some_and(|found| found.opens);
    assert!(opens(Asked::Now) && opens(Asked::ForWordAt(7)));
    assert!(!opens(Asked::No) && !opens(Asked::ForWordAt(0)));
}

#[test]
fn a_clause_on_its_own_gets_no_other_clauses() {
    for dialect in [Dialect::MySql, Dialect::Postgres] {
        let words = |clause, marked| -> Vec<String> {
            let items = in_clause(dialect, clause, marked).items;
            items.into_iter().map(|s| s.insert).collect()
        };
        let has = |found: &[String], word: &str| found.iter().any(|f| f == word);
        let after = words(TableClause::Where, "id = 1 |");
        assert!(has(&after, "AND") && has(&after, "OR"));
        let order = words(TableClause::OrderBy, "id |");
        assert!(has(&order, "DESC") && has(&order, "ASC"));
        for word in super::words::OTHER_CLAUSES {
            assert!(!has(&after, word) && !has(&order, word), "{word}");
        }
        // A query in it can have them.
        let inner = words(
            TableClause::Where,
            "id IN (SELECT id FROM log WHERE at = 1 |)",
        );
        assert!(has(&inner, "LIMIT"), "{inner:?}");
        let tables = words(TableClause::Where, "id IN (SELECT id FROM |)");
        assert!(has(&tables, "customers"));
    }
}
