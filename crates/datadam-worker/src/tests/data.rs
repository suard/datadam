//! Names, table filters and the rows of tables.

use super::*;

#[tokio::test]
async fn names_come_with_the_columns_and_keys_of_their_tables() {
    let db = Arc::new(FakeDatabase::default());
    let table = |name: &str| TableInfo {
        name: name.into(),
        kind: TableKind::Table,
        engine: None,
        rows_estimate: None,
        comment: String::new(),
    };
    let column = |table: &str, name: &str| TableColumn {
        table: table.into(),
        name: name.into(),
        column_type: "int".into(),
        nullable: false,
        primary: false,
        comment: String::new(),
    };
    let key = ForeignKey {
        name: "fk".into(),
        table: "orders".into(),
        columns: vec!["customer_id".into()],
        ref_database: "shop".into(),
        ref_table: "customers".into(),
        ref_columns: vec!["id".into()],
    };
    *db.schema.lock().unwrap() = Schema::new(
        vec![table("customers"), table("orders")],
        vec![column("customers", "id"), column("orders", "customer_id")],
        vec![key],
    );
    let (worker, _, _) = worker(&db);
    let cfg = ConnectionConfig::new(DriverKind::MariaDb);
    connect(&worker, &cfg).await;
    let ask = Request::LoadSchema {
        conn: cfg.id,
        round: 3,
        database: "shop".into(),
    };
    let Response::SchemaLoaded { round, result, .. } = worker.run(ask).await else {
        panic!("another answer");
    };
    let schema = result.unwrap();
    assert_eq!(round, 3);
    assert_eq!(
        schema.table("orders").unwrap().columns[0].name,
        "customer_id"
    );
    assert_eq!(schema.foreign_keys.len(), 1);
}

#[tokio::test]
async fn table_filter_that_starts_a_statement_is_not_sent() {
    let (db, worker, cfg) = connected().await;
    let select = |filter| select_table(cfg.id, filter, ConnectionMode::Normal);
    let resp = worker.run(select("1; DROP TABLE orders")).await;
    assert!(matches!(resp, Response::QueryDone { result: Err(_), .. }));
    assert!(db.executed.lock().unwrap().is_empty());

    let resp = worker.run(select("id = 1")).await;
    assert!(matches!(resp, Response::QueryDone { result: Ok(_), .. }));
    assert_eq!(
        *db.executed.lock().unwrap(),
        ["SELECT * FROM shop.orders WHERE id = 1 LIMIT 10"]
    );
}

#[tokio::test]
async fn a_table_filter_is_read_in_the_servers_dialect() {
    let db = Arc::new(FakeDatabase::with_flavor(DriverKind::Postgres));
    let (worker, _, _) = worker(&db);
    let cfg = ConnectionConfig::new(DriverKind::Postgres);
    connect(&worker, &cfg).await;
    let select = |filter| select_table(cfg.id, filter, ConnectionMode::ReadOnly);
    // MySQL reads one long string here, PostgreSQL a DROP TABLE.
    let resp = worker.run(select(r"a = 'x\'; DROP TABLE t; --'")).await;
    assert!(matches!(resp, Response::QueryDone { result: Err(_), .. }));
    // MySQL sees no write in this one.
    let resp = worker.run(select("nextval('s') > 0")).await;
    assert!(matches!(resp, Response::QueryDone { result: Err(_), .. }));
    assert!(executed(&db).is_empty());

    let resp = worker.run(select("a = $$;$$")).await;
    assert!(matches!(resp, Response::QueryDone { result: Ok(_), .. }));
}

#[tokio::test]
async fn rows_come_with_their_widest_values() {
    let cfg = ConnectionConfig::new(DriverKind::MariaDb);
    let table = select_table(cfg.id, "", ConnectionMode::Normal);
    for request in [execute(cfg.id, 1, "SELECT 1", false), table] {
        let what = format!("{request:?}");
        // New rows for each: they would remember it.
        let mut db = FakeDatabase::default();
        db.result.rows = vec![vec![Cell::Text("four".into())]; 3].into();
        let (worker, _, _) = worker(&Arc::new(db));
        connect(&worker, &cfg).await;
        let Response::QueryDone { result, .. } = worker.run(request).await else {
            panic!("another answer to {what}");
        };
        let sets = result.unwrap().sets;
        let before = cells_read();
        assert_eq!(sets[0].rows.widest(), [4], "{what}");
        assert_eq!(cells_read(), before, "worked out again after {what}");
    }
}

#[tokio::test]
async fn what_the_app_gets_is_freed_on_the_other_thread() {
    let cfg = ConnectionConfig::new(DriverKind::MariaDb);
    let table = select_table(cfg.id, "", ConnectionMode::Normal);
    let names = Request::LoadSchema {
        conn: cfg.id,
        round: 1,
        database: "shop".into(),
    };
    for request in [execute(cfg.id, 1, "SELECT 1", false), table, names] {
        let what = format!("{request:?}");
        let (mut worker, connector, _) = worker(&Arc::new(FakeDatabase::default()));
        let (bin, freed) = Bin::new();
        worker.0.bin = bin;
        connect(&worker, &cfg).await;
        let answer = worker.run(request).await;
        // The fake database has the same rows.
        drop((worker, connector));
        assert!(freed.try_recv().is_err(), "{what}");
        drop(answer);
        assert_eq!(freed.iter().count(), 1, "{what}");
    }
}
