//! Integration test against a real MySQL or MariaDB server.
//!
//! Skipped unless `DATADAM_TEST_PORT` is set, e.g.:
//!
//! ```sh
//! docker run -d -e MARIADB_ROOT_PASSWORD=secret -p 3307:3306 mariadb:11
//! DATADAM_TEST_PORT=3307 DATADAM_TEST_PASSWORD=secret cargo test -p datadam-mysql --test mysql_integration
//! ```

use datadam_core::domain::{Cell, ColumnOrigin, EditValue, RowEdit, RowKey, TableKind};
use datadam_core::domain::{ConnectionConfig, ConnectionMode, DriverKind};
use datadam_core::error::DbError;
use datadam_core::ports::Connector;
use datadam_mysql::MySqlConnector;

fn config() -> Option<ConnectionConfig> {
    let port = std::env::var("DATADAM_TEST_PORT").ok()?.parse().ok()?;
    let mut cfg = ConnectionConfig::new(DriverKind::MySql);
    cfg.host = std::env::var("DATADAM_TEST_HOST").unwrap_or_else(|_| "127.0.0.1".into());
    cfg.port = port;
    cfg.user = std::env::var("DATADAM_TEST_USER").unwrap_or_else(|_| "root".into());
    cfg.password = std::env::var("DATADAM_TEST_PASSWORD").unwrap_or_default();
    Some(cfg)
}

#[tokio::test]
async fn end_to_end() {
    let Some(cfg) = config() else {
        eprintln!("DATADAM_TEST_PORT not set — test skipped");
        return;
    };
    let conn = MySqlConnector.connect(&cfg).await.expect("connect");
    eprintln!("Server: {}", conn.server_info().label());

    // Set up the schema (several statements at once).
    let setup = "DROP DATABASE IF EXISTS datadam_test;
        CREATE DATABASE datadam_test;
        USE datadam_test;
        CREATE TABLE customer (
            id INT AUTO_INCREMENT PRIMARY KEY,
            name VARCHAR(100) NOT NULL COMMENT 'full name',
            email VARCHAR(200) NULL,
            photo BLOB NULL,
            created_at DATETIME(3) NOT NULL DEFAULT CURRENT_TIMESTAMP(3),
            UNIQUE KEY uq_email (email)
        ) COMMENT 'customers';
        CREATE VIEW customer_names AS SELECT id, name FROM customer;
        INSERT INTO customer (name, email, photo) VALUES
            ('Ada', 'ada@example.org', x'DEADBEEF'),
            ('Grace', NULL, NULL),
            ('Émile', 'emile@example.org', NULL);";
    let sets = conn.execute(setup, None, 100).await.expect("setup");
    let insert = sets.last().unwrap();
    assert_eq!(insert.affected_rows, 3);
    assert!(insert.last_insert_id.is_some());

    let dbs = conn.list_databases().await.unwrap();
    assert!(dbs.iter().any(|d| d == "datadam_test"));

    let tables = conn.list_tables("datadam_test").await.unwrap();
    let names: Vec<_> = tables
        .iter()
        .map(|t| (t.name.as_str(), t.kind.clone()))
        .collect();
    assert_eq!(
        names,
        vec![
            ("customer", TableKind::Table),
            ("customer_names", TableKind::View)
        ]
    );

    let s = conn
        .table_structure("datadam_test", "customer")
        .await
        .unwrap();
    assert_eq!(s.columns.len(), 5);
    assert_eq!(s.columns[0].key, "PRI");
    assert_eq!(s.columns[1].comment, "full name");
    assert!(!s.columns[1].nullable && s.columns[2].nullable);
    assert!(s.indexes.iter().any(|i| i.name == "uq_email" && i.unique));
    let primary: Vec<_> = s.indexes.iter().filter(|i| i.primary).collect();
    assert_eq!(primary.len(), 1);
    assert_eq!(primary[0].name, "PRIMARY");
    assert!(s.ddl.contains("CREATE TABLE"));
    let view = conn
        .table_structure("datadam_test", "customer_names")
        .await
        .unwrap();
    assert!(view.ddl.contains("VIEW"));

    // Data viewer SELECT with filter, ordering and limit.
    let sql = conn.select_table_sql("datadam_test", "customer", "id > 0", "id DESC", 2);
    let sets = conn.execute(&sql, None, 2).await.unwrap();
    assert_eq!(sets.len(), 1);
    let rs = &sets[0];
    assert_eq!(rs.columns.len(), 5);
    assert_eq!(rs.rows.len(), 2);
    assert!(matches!(&rs.rows[0][1], Cell::Text(s) if s == "Émile"));
    assert!(matches!(&rs.rows[1][2], Cell::Null));

    // Binary column, default database, truncation and multiple result sets.
    let sets = conn
        .execute(
            "SELECT photo FROM customer WHERE id = 1; SELECT * FROM customer",
            Some("datadam_test"),
            1,
        )
        .await
        .unwrap();
    assert_eq!(sets.len(), 2);
    assert!(
        matches!(&sets[0].rows[0][0], Cell::Binary { len: 4, preview } if preview == "0xDEADBEEF")
    );
    assert!(sets[1].truncated);
    assert_eq!(sets[1].rows.len(), 1);

    // Errors come back cleanly.
    let err = conn
        .execute("SELECT * FROM does_not_exist", Some("datadam_test"), 10)
        .await
        .unwrap_err();
    assert!(format!("{err:#}").contains("does_not_exist"));

    // Row edits: insert, fetch, update (also with unchanged values), delete.
    let text = |s: &str| EditValue::Text(s.into());
    let id_key = |id: &str| RowKey(vec![("id".into(), id.into())]);
    let tricky = "O'Brien \\ \"quoted\"\nsecond line";
    let affected = conn
        .apply_edit(&RowEdit::Insert {
            database: "datadam_test".into(),
            table: "customer".into(),
            values: vec![
                ("name".into(), text(tricky)),
                ("email".into(), EditValue::Null),
            ],
        })
        .await
        .unwrap();
    assert_eq!(affected, 1);
    let row = conn
        .fetch_row("datadam_test", "customer", &id_key("4"))
        .await
        .unwrap();
    assert!(matches!(&row[1], Cell::Text(s) if s == tricky));
    assert!(matches!(&row[2], Cell::Null));

    let update = |name: &str| RowEdit::Update {
        database: "datadam_test".into(),
        table: "customer".into(),
        key: id_key("4"),
        set: vec![("name".into(), text(name))],
    };
    assert_eq!(conn.apply_edit(&update("Hopper")).await.unwrap(), 1);
    // Same value again: MySQL reports 0 changed rows, which is still fine.
    assert_eq!(conn.apply_edit(&update("Hopper")).await.unwrap(), 0);

    // Long values are fetched whole (the grid truncates them).
    let long = "x".repeat(20_000);
    conn.apply_edit(&RowEdit::Update {
        database: "datadam_test".into(),
        table: "customer".into(),
        key: id_key("4"),
        set: vec![("email".into(), text(&long))],
    })
    .await
    .unwrap_err(); // email is VARCHAR(200): the server rejects it in strict mode
    conn.execute(
        "ALTER TABLE customer DROP INDEX uq_email, MODIFY email TEXT NULL",
        Some("datadam_test"),
        1,
    )
    .await
    .unwrap();
    conn.apply_edit(&RowEdit::Update {
        database: "datadam_test".into(),
        table: "customer".into(),
        key: id_key("4"),
        set: vec![("email".into(), text(&long))],
    })
    .await
    .unwrap();
    let row = conn
        .fetch_row("datadam_test", "customer", &id_key("4"))
        .await
        .unwrap();
    assert!(matches!(&row[2], Cell::Text(s) if s.len() == 20_000));

    let delete = RowEdit::Delete {
        database: "datadam_test".into(),
        table: "customer".into(),
        key: id_key("4"),
    };
    assert_eq!(conn.apply_edit(&delete).await.unwrap(), 1);
    let err = conn.apply_edit(&delete).await.unwrap_err();
    assert!(format!("{err:#}").contains("not found"));
    assert!(matches!(err, DbError::NotFound(_)), "{err:?}");
    assert!(matches!(
        conn.apply_edit(&update("Gone")).await,
        Err(DbError::NotFound(_))
    ));
    assert!(matches!(
        conn.fetch_row("datadam_test", "customer", &id_key("4"))
            .await,
        Err(DbError::NotFound(_))
    ));

    conn.execute("DROP DATABASE datadam_test", None, 10)
        .await
        .unwrap();
    conn.close().await.unwrap();
}

#[tokio::test]
async fn read_only_session_refuses_writes() {
    let Some(mut cfg) = config() else {
        eprintln!("DATADAM_TEST_PORT not set — test skipped");
        return;
    };
    let rw = MySqlConnector.connect(&cfg).await.expect("connect");
    rw.execute(
        "CREATE DATABASE IF NOT EXISTS datadam_ro;
         CREATE TABLE IF NOT EXISTS datadam_ro.t (id INT PRIMARY KEY);
         REPLACE INTO datadam_ro.t VALUES (1);",
        None,
        10,
    )
    .await
    .expect("setup");

    cfg.mode = ConnectionMode::ReadOnly;
    let ro = MySqlConnector
        .connect(&cfg)
        .await
        .expect("connect read-only");
    let sets = ro
        .execute("SELECT COUNT(*) FROM t", Some("datadam_ro"), 10)
        .await
        .expect("reading still works");
    assert!(matches!(&sets[0].rows[0][0], Cell::Text(s) if s == "1"));

    // Several times, so more than one pooled connection is checked.
    for _ in 0..3 {
        let e = ro
            .execute("UPDATE t SET id = 2", Some("datadam_ro"), 10)
            .await
            .expect_err("the server must refuse writes");
        assert!(format!("{e:#}").contains("READ ONLY"), "{e:#}");
    }
    let e = ro
        .apply_edit(&RowEdit::Delete {
            database: "datadam_ro".into(),
            table: "t".into(),
            key: RowKey(vec![("id".into(), "1".into())]),
        })
        .await
        .expect_err("row edits are refused too");
    assert!(format!("{e:#}").contains("READ ONLY"), "{e:#}");

    rw.execute("DROP DATABASE datadam_ro", None, 10)
        .await
        .expect("cleanup");
}

#[tokio::test]
async fn foreign_keys_and_referenced_row() {
    let Some(cfg) = config() else {
        eprintln!("DATADAM_TEST_PORT not set — test skipped");
        return;
    };
    let conn = MySqlConnector.connect(&cfg).await.expect("connect");
    conn.execute(
        "DROP DATABASE IF EXISTS datadam_fk;
         CREATE DATABASE datadam_fk;
         USE datadam_fk;
         CREATE TABLE country (code CHAR(2) PRIMARY KEY, name VARCHAR(50));
         CREATE TABLE customer (id INT PRIMARY KEY, name VARCHAR(50),
             country CHAR(2), FOREIGN KEY (country) REFERENCES country(code));
         CREATE TABLE orders (id INT PRIMARY KEY, customer_id INT,
             CONSTRAINT fk_customer FOREIGN KEY (customer_id) REFERENCES customer(id));
         CREATE TABLE a (x INT, y INT, PRIMARY KEY (x, y));
         CREATE TABLE b (id INT PRIMARY KEY, ax INT, ay INT,
             CONSTRAINT fk_ab FOREIGN KEY (ax, ay) REFERENCES a(x, y));
         INSERT INTO country VALUES ('NL', 'Netherlands');
         INSERT INTO customer VALUES (1, 'Ada', 'NL');
         INSERT INTO orders VALUES (10, 1);",
        None,
        10,
    )
    .await
    .expect("setup");

    let keys = conn.foreign_keys("datadam_fk").await.expect("foreign keys");
    assert_eq!(keys.len(), 3, "{keys:?}");
    let ab = keys
        .iter()
        .find(|k| k.name == "fk_ab")
        .expect("composite key");
    assert_eq!(ab.table, "b");
    assert_eq!(ab.columns, ["ax", "ay"]);
    assert_eq!(ab.ref_database, "datadam_fk");
    assert_eq!(ab.ref_table, "a");
    assert_eq!(ab.ref_columns, ["x", "y"]);
    let oc = keys.iter().find(|k| k.name == "fk_customer").unwrap();
    assert_eq!(
        (oc.columns.clone(), oc.ref_table.clone()),
        (vec!["customer_id".to_string()], "customer".to_string())
    );

    let sets = conn
        .execute(
            "SELECT o.customer_id AS c, 1 + o.id FROM orders o",
            Some("datadam_fk"),
            10,
        )
        .await
        .unwrap();
    assert_eq!(
        sets[0].columns[0].origin,
        Some(ColumnOrigin {
            database: "datadam_fk".into(),
            table: "orders".into(),
            column: "customer_id".into()
        })
    );
    assert_eq!(sets[0].columns[1].origin, None);

    let key = |v: &str| RowKey(vec![("id".into(), v.into())]);
    let (columns, cells) = conn
        .fetch_referenced("datadam_fk", "customer", &key("1"))
        .await
        .unwrap()
        .expect("row 1 exists");
    let names: Vec<_> = columns.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["id", "name", "country"]);
    assert!(matches!(&cells[2], Cell::Text(s) if s == "NL"));
    assert!(
        conn.fetch_referenced("datadam_fk", "customer", &key("999"))
            .await
            .unwrap()
            .is_none()
    );

    conn.execute("DROP DATABASE datadam_fk", None, 10)
        .await
        .unwrap();
}

#[tokio::test]
async fn table_properties_and_count() {
    let Some(cfg) = config() else {
        eprintln!("DATADAM_TEST_PORT not set — test skipped");
        return;
    };
    let conn = MySqlConnector.connect(&cfg).await.expect("connect");
    conn.execute(
        "DROP DATABASE IF EXISTS datadam_info;
         CREATE DATABASE datadam_info;
         USE datadam_info;
         CREATE TABLE `odd name` (id INT AUTO_INCREMENT PRIMARY KEY, v VARCHAR(10))
             ENGINE=InnoDB COMMENT='hello';
         INSERT INTO `odd name` (v) VALUES ('a'), ('b'), ('c');
         CREATE VIEW v AS SELECT * FROM `odd name`;",
        None,
        10,
    )
    .await
    .expect("setup");

    let t = conn
        .table_properties("datadam_info", "odd name")
        .await
        .expect("table properties");
    assert_eq!(t.kind, TableKind::Table);
    assert_eq!(t.engine.as_deref(), Some("InnoDB"));
    assert_eq!(t.comment, "hello");
    assert_eq!(t.auto_increment, Some(4));
    assert!(t.data_length.is_some());
    let created = t.created.expect("created");
    assert_eq!(created.len(), "2026-12-22 14:03:00".len(), "{created}");
    assert_eq!(
        conn.count_rows("datadam_info", "odd name").await.unwrap(),
        3
    );

    let v = conn
        .table_properties("datadam_info", "v")
        .await
        .expect("view properties");
    assert_eq!(v.kind, TableKind::View);
    assert_eq!(v.data_length, None);
    assert_eq!(v.engine, None);
    assert_eq!(conn.count_rows("datadam_info", "v").await.unwrap(), 3);
}

/// MySQL 8 caches `information_schema.TABLES` statistics for a day by
/// default; the properties must be fresh.
#[tokio::test]
async fn table_properties_are_fresh() {
    let Some(cfg) = config() else {
        eprintln!("DATADAM_TEST_PORT not set — test skipped");
        return;
    };
    let conn = MySqlConnector.connect(&cfg).await.expect("connect");
    conn.execute(
        "DROP DATABASE IF EXISTS datadam_fresh;
         CREATE DATABASE datadam_fresh;
         USE datadam_fresh;
         CREATE TABLE t (id INT AUTO_INCREMENT PRIMARY KEY);",
        None,
        10,
    )
    .await
    .expect("setup");
    // Reading once fills the cache.
    conn.table_properties("datadam_fresh", "t").await.unwrap();
    conn.execute("INSERT INTO datadam_fresh.t VALUES (), (), ();", None, 10)
        .await
        .expect("insert");
    let after = conn.table_properties("datadam_fresh", "t").await.unwrap();
    assert_eq!(after.auto_increment, Some(4));
}

#[tokio::test]
async fn errors_say_what_went_wrong() {
    let Some(cfg) = config() else {
        eprintln!("DATADAM_TEST_PORT not set — test skipped");
        return;
    };
    let mut wrong = cfg.clone();
    wrong.password = "not the password".into();
    let err = MySqlConnector.connect(&wrong).await.err().expect("refused");
    assert!(matches!(err, DbError::AccessDenied(_)), "{err:?}");

    let mut nowhere = cfg.clone();
    nowhere.port = 1;
    let err = MySqlConnector
        .connect(&nowhere)
        .await
        .err()
        .expect("unreachable");
    assert!(matches!(err, DbError::Unreachable(_)), "{err:?}");

    let conn = MySqlConnector.connect(&cfg).await.expect("connect");
    let err = conn.execute("SELEC 1", None, 10).await.unwrap_err();
    assert!(matches!(err, DbError::Query(_)), "{err:?}");

    conn.close().await.unwrap();
}

/// A session keeps its transaction between runs: others see the change only
/// after Commit, and Rollback (or closing the session) throws it away.
#[tokio::test]
async fn sessions_keep_a_transaction_between_runs() {
    let Some(cfg) = config() else {
        eprintln!("DATADAM_TEST_PORT not set — test skipped");
        return;
    };
    let conn = MySqlConnector.connect(&cfg).await.expect("connect");
    conn.execute(
        "DROP DATABASE IF EXISTS datadam_tx;
         CREATE DATABASE datadam_tx;
         CREATE TABLE datadam_tx.t (id INT PRIMARY KEY) ENGINE=InnoDB;",
        None,
        10,
    )
    .await
    .expect("setup");
    let count = async || match &conn
        .execute("SELECT COUNT(*) FROM datadam_tx.t", None, 1)
        .await
        .unwrap()[0]
        .rows[0][0]
    {
        Cell::Text(n) => n.clone(),
        other => panic!("unexpected {other:?}"),
    };

    let session = conn.open_session().await.expect("session");
    session.begin().await.unwrap();
    session
        .execute("INSERT INTO t VALUES (1)", Some("datadam_tx"), 10)
        .await
        .unwrap();
    // A second run on the same session is still in the transaction.
    session
        .execute("INSERT INTO t VALUES (2)", Some("datadam_tx"), 10)
        .await
        .unwrap();
    assert_eq!(count().await, "0", "not visible before commit");
    session.commit().await.unwrap();
    assert_eq!(count().await, "2");

    session.begin().await.unwrap();
    session
        .execute("DELETE FROM datadam_tx.t", None, 10)
        .await
        .unwrap();
    session.rollback().await.unwrap();
    assert_eq!(count().await, "2", "rollback keeps the rows");

    session.begin().await.unwrap();
    session
        .execute("DELETE FROM datadam_tx.t", None, 10)
        .await
        .unwrap();
    session.close().await.unwrap();
    assert_eq!(count().await, "2", "closing rolls back");

    conn.execute("DROP DATABASE datadam_tx", None, 1)
        .await
        .unwrap();
}

/// A session of a read-only connection is read-only too.
#[tokio::test]
async fn read_only_sessions_refuse_writes() {
    let Some(mut cfg) = config() else {
        eprintln!("DATADAM_TEST_PORT not set — test skipped");
        return;
    };
    cfg.mode = ConnectionMode::ReadOnly;
    let conn = MySqlConnector.connect(&cfg).await.expect("connect");
    let session = conn.open_session().await.expect("session");
    let err = session
        .execute("CREATE DATABASE datadam_ro_should_fail", None, 1)
        .await
        .err();
    assert!(err.is_some(), "a read-only session must refuse writes");
    session.close().await.unwrap();
}

#[tokio::test]
async fn sessions_report_the_servers_transaction_state() {
    let Some(cfg) = config() else {
        eprintln!("DATADAM_TEST_PORT not set — test skipped");
        return;
    };
    let conn = MySqlConnector.connect(&cfg).await.expect("connect");
    conn.execute(
        "DROP DATABASE IF EXISTS datadam_txstate;
         CREATE DATABASE datadam_txstate;
         CREATE TABLE datadam_txstate.t (id INT PRIMARY KEY) ENGINE=InnoDB;",
        None,
        10,
    )
    .await
    .expect("setup");
    let db = Some("datadam_txstate");
    let s = conn.open_session().await.expect("session");
    assert!(!s.in_transaction().await.unwrap(), "fresh session");

    s.begin().await.unwrap();
    s.execute("INSERT INTO t VALUES (1)", db, 10).await.unwrap();
    assert!(s.in_transaction().await.unwrap(), "after begin and insert");
    s.execute("SELECT * FROM t", db, 10).await.unwrap();
    assert!(s.in_transaction().await.unwrap(), "a read keeps it open");

    // DDL commits before it runs, even when it fails.
    assert!(s.execute("DROP TABLE missing", db, 10).await.is_err());
    assert!(!s.in_transaction().await.unwrap(), "failed DDL committed");

    // The user's own BEGIN, then a failing statement: still open.
    assert!(
        s.execute(
            "BEGIN; INSERT INTO t VALUES (2); INSERT INTO nope VALUES (1)",
            db,
            10
        )
        .await
        .is_err()
    );
    assert!(s.in_transaction().await.unwrap(), "user's BEGIN stays open");
    s.rollback().await.unwrap();
    assert!(!s.in_transaction().await.unwrap(), "after rollback");

    // Autocommit off opens one on the next write.
    s.execute("SET autocommit = 0; INSERT INTO t VALUES (3)", db, 10)
        .await
        .unwrap();
    assert!(s.in_transaction().await.unwrap(), "autocommit off");
    s.execute("SET autocommit = 1", db, 10).await.unwrap();
    assert!(!s.in_transaction().await.unwrap(), "autocommit on commits");

    s.close().await.unwrap();
    conn.execute("DROP DATABASE datadam_txstate", None, 1)
        .await
        .unwrap();
}

#[tokio::test]
async fn a_failing_later_statement_fails_the_script() {
    let Some(cfg) = config() else {
        eprintln!("DATADAM_TEST_PORT not set — test skipped");
        return;
    };
    let conn = MySqlConnector.connect(&cfg).await.expect("connect");
    let result = conn
        .execute("SELECT 1; SELECT * FROM mysql.nope; SELECT 2", None, 10)
        .await;
    assert!(result.is_err(), "{result:?}");
    // The connection is fine afterwards.
    assert_eq!(conn.execute("SELECT 3", None, 1).await.unwrap().len(), 1);
}

#[tokio::test]
async fn a_fetched_row_shows_dates_as_the_grid_does() {
    let Some(cfg) = config() else {
        eprintln!("DATADAM_TEST_PORT not set — test skipped");
        return;
    };
    let conn = MySqlConnector.connect(&cfg).await.expect("connect");
    conn.execute(
        "DROP DATABASE IF EXISTS datadam_dates;
         CREATE DATABASE datadam_dates;
         CREATE TABLE datadam_dates.t (id INT PRIMARY KEY, d DATE, dt DATETIME, t TIME);
         INSERT INTO datadam_dates.t VALUES (1, '2025-02-03', '2025-02-03 04:05:06', '07:08:09');",
        None,
        10,
    )
    .await
    .expect("setup");
    let key = datadam_core::domain::RowKey(vec![("id".into(), "1".into())]);
    let row = conn.fetch_row("datadam_dates", "t", &key).await.unwrap();
    let grid = conn
        .execute("SELECT * FROM datadam_dates.t", None, 1)
        .await
        .unwrap();
    let text = |cells: &[Cell]| -> Vec<String> {
        cells
            .iter()
            .map(|c| match c {
                Cell::Text(s) => s.clone(),
                other => format!("{other:?}"),
            })
            .collect()
    };
    assert_eq!(
        text(&row),
        ["1", "2025-02-03", "2025-02-03 04:05:06", "07:08:09"]
    );
    assert_eq!(
        text(&row),
        text(&grid[0].rows[0]),
        "fetched row matches the grid"
    );
    conn.execute("DROP DATABASE datadam_dates", None, 1)
        .await
        .unwrap();
}
