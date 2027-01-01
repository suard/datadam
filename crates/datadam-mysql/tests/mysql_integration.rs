//! Integration test against a real MySQL or MariaDB server.
//!
//! Skipped unless `DATADAM_TEST_PORT` is set, e.g.:
//!
//! ```sh
//! docker run -d -e MARIADB_ROOT_PASSWORD=secret -p 3307:3306 mariadb:11
//! DATADAM_TEST_PORT=3307 DATADAM_TEST_PASSWORD=secret cargo test -p datadam-mysql --test mysql_integration
//! ```
//!
//! `DATADAM_TEST_OTHER_PORT` is a second server with the same user and password,
//! for the test that must not end up there. The first one then needs a socket
//! path that is free on this computer, such as `--socket=/tmp/dd-test-a.sock`.

use std::sync::Arc;
use std::time::{Duration, Instant};

use datadam_core::domain::Script;
use datadam_core::domain::calls::known_functions;
use datadam_core::domain::failure::Failure;
use datadam_core::domain::{
    Cell, ColumnOrigin, Dialect, EditValue, FirstRows, ForeignKey, ResultSet, RowEdit, RowKey,
    ServerError, TableKind,
};
use datadam_core::domain::{ConnectionConfig, ConnectionMode, DriverKind, Rows, off_ui};
use datadam_core::error::{DbError, ExportError};
use datadam_core::ports::{
    CHANGES_SOMETHING, Connector, Database, IN_TRANSACTION, RowSink, Session,
};
use datadam_mysql::MySqlConnector;
use mysql_async::prelude::Queryable;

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
    assert!(matches!(&rs.rows.row(0).unwrap()[1], Cell::Text(s) if s == "Émile"));
    assert!(matches!(&rs.rows.row(1).unwrap()[2], Cell::Null));

    // A comment ends with its own field.
    for (filter, order_by) in [
        ("id > 0 -- one", "id DESC"),
        ("id > 0 # one", "id DESC -- two"),
        ("id > 0 --", "id DESC #"),
        ("id > 0 /* one */", "id DESC /* two */"),
    ] {
        let sql = conn.select_table_sql("datadam_test", "customer", filter, order_by, 2);
        let sets = conn.execute(&sql, None, 200).await.unwrap();
        let rows = &sets[0].rows;
        let name = |row| rows.cell(row, 1).unwrap().to_clipboard();
        assert_eq!(rows.len(), 2, "{sql}");
        assert_eq!([name(0), name(1)], ["Émile", "Grace"], "{sql}");
    }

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
        matches!(&sets[0].rows.row(0).unwrap()[0], Cell::Binary { len: 4, preview } if preview == "0xDEADBEEF")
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
    assert!(matches!(&sets[0].rows.row(0).unwrap()[0], Cell::Text(s) if s == "1"));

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
async fn columns_of_all_tables() {
    let Some(cfg) = config() else {
        eprintln!("DATADAM_TEST_PORT not set — test skipped");
        return;
    };
    let conn = MySqlConnector.connect(&cfg).await.expect("connect");
    conn.execute(
        "DROP DATABASE IF EXISTS datadam_columns;
         CREATE DATABASE datadam_columns;
         USE datadam_columns;
         CREATE TABLE `odd ``name` (`b c` INT NOT NULL COMMENT 'it''s', a VARCHAR(5),
             twice INT AS (`b c` * 2), PRIMARY KEY (`b c`));
         CREATE TABLE pair (y INT, x INT, z INT, PRIMARY KEY (x, y));
         CREATE VIEW v AS SELECT a AS `Größe` FROM `odd ``name`;",
        None,
        10,
    )
    .await
    .expect("setup");
    let columns = conn.columns("datadam_columns").await.expect("columns");
    let of = |table: &str| -> Vec<_> {
        let own = columns.iter().filter(|c| c.table == table);
        own.map(|c| (c.name.as_str(), c.primary, c.nullable))
            .collect()
    };
    assert_eq!(
        of("odd `name"),
        [
            ("b c", true, false),
            ("a", false, true),
            ("twice", false, true)
        ]
    );
    assert_eq!(
        of("pair"),
        [("y", true, false), ("x", true, false), ("z", false, true)]
    );
    assert_eq!(of("v"), [("Größe", false, true)]);
    let first = columns.iter().find(|c| c.name == "b c").unwrap();
    assert_eq!(first.comment, "it's");
    assert!(first.column_type.starts_with("int"), "{first:?}");
    assert!(conn.columns("datadam_none").await.unwrap().is_empty());
    conn.execute("DROP DATABASE datadam_columns", None, 10)
        .await
        .expect("cleanup");
}

/// Every word this server knows works as a name, the way we write it.
#[tokio::test]
async fn names_are_quoted_when_the_server_needs_it() {
    let Some(cfg) = config() else {
        eprintln!("DATADAM_TEST_PORT not set — test skipped");
        return;
    };
    let conn = MySqlConnector.connect(&cfg).await.expect("connect");
    let words = "SELECT WORD FROM information_schema.KEYWORDS";
    let sets = conn.execute(words, None, 5_000).await.expect("keywords");
    let mut wrong = Vec::new();
    let mut tried = 0;
    let rows = &sets[0].rows;
    for row in 0..rows.len() {
        let Some(Cell::Text(word)) = rows.cell(row, 0) else {
            continue;
        };
        // MariaDB lists its operators too.
        if !word.starts_with(|c: char| c.is_ascii_alphabetic()) {
            continue;
        }
        tried += 1;
        let quoted = Dialect::MySql.quote_ident(word);
        let ident = Dialect::MySql.ident(word);
        let sql = format!("SELECT {ident} FROM (SELECT 42 AS {quoted}) t");
        let answer = conn.execute(&sql, None, 10).await;
        let fits = answer.is_ok_and(
            |sets| matches!(sets[0].rows.row(0).map(|r| &r[0]), Some(Cell::Text(v)) if v == "42"),
        );
        if !fits {
            wrong.push(word.clone());
        }
    }
    assert!(tried > 300, "{tried}");
    assert!(wrong.is_empty(), "{wrong:?}");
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
        .fetch_referenced("datadam_fk", "customer", &key("1"), None)
        .await
        .unwrap()
        .expect("row 1 exists");
    let names: Vec<_> = columns.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["id", "name", "country"]);
    assert!(matches!(&cells[2], Cell::Text(s) if s == "NL"));
    assert!(
        conn.fetch_referenced("datadam_fk", "customer", &key("999"), None)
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
        .rows
        .row(0)
        .unwrap()[0]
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

/// Also when the choice was typed, or made in a run before this one.
#[tokio::test]
async fn sessions_say_which_database_they_are_in() {
    let Some(mut cfg) = config() else {
        eprintln!("DATADAM_TEST_PORT not set — test skipped");
        return;
    };
    let conn = MySqlConnector.connect(&cfg).await.expect("connect");
    conn.execute(
        "DROP DATABASE IF EXISTS `datadam_in é`; CREATE DATABASE `datadam_in é`;
         DROP DATABASE IF EXISTS datadam_in_b; CREATE DATABASE datadam_in_b;",
        None,
        1,
    )
    .await
    .expect("setup");
    let s = conn.open_session().await.expect("session");
    let now = async || s.current_database().await.unwrap();
    let run = async |sql: &str, database: Option<&str>| s.execute(sql, database, 1).await;

    assert_eq!(now().await, None, "before any choice");
    run("SELECT 1", Some("datadam_in é")).await.unwrap();
    assert_eq!(now().await.as_deref(), Some("datadam_in é"), "chosen");
    run("SELECT 1", None).await.unwrap();
    assert_eq!(now().await.as_deref(), Some("datadam_in é"), "still there");
    run("USE datadam_in_b", None).await.unwrap();
    assert_eq!(now().await.as_deref(), Some("datadam_in_b"), "typed");
    // The script fails after it went to the other one.
    run("USE `datadam_in é`; SELECT nope", None)
        .await
        .unwrap_err();
    assert_eq!(now().await.as_deref(), Some("datadam_in é"), "failed run");

    // Asking neither ends a transaction nor needs one.
    s.begin().await.unwrap();
    now().await;
    assert!(s.in_transaction().await.unwrap());
    s.rollback().await.unwrap();

    run("DROP DATABASE `datadam_in é`", None).await.unwrap();
    assert_eq!(now().await, None, "its database is gone");
    s.close().await.unwrap();
    s.current_database().await.expect_err("a closed session");

    cfg.database = Some("datadam_in_b".into());
    let conn = MySqlConnector.connect(&cfg).await.expect("connect");
    let s = conn.open_session().await.expect("session");
    let now = s.current_database().await.unwrap();
    assert_eq!(now.as_deref(), Some("datadam_in_b"), "from the settings");
    conn.execute("DROP DATABASE datadam_in_b", None, 1)
        .await
        .unwrap();
}

/// Passes everything on to the server, but the question which server a session
/// is on. That becomes one that the server refuses, or with `late` one that is
/// answered after more time than there is for it. Returns the port.
async fn server_without_a_name(port: u16, late: bool) -> u16 {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    const ASKED: &[u8] = b"@@hostname";

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let here = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((from, _)) = listener.accept().await {
            tokio::spawn(async move {
                let to = tokio::net::TcpStream::connect(("127.0.0.1", port)).await?;
                let (mut from_client, mut to_client) = from.into_split();
                let (mut from_server, mut to_server) = to.into_split();
                tokio::spawn(
                    async move { tokio::io::copy(&mut from_server, &mut to_client).await },
                );
                let mut packet = vec![0; 1 << 16];
                loop {
                    let n = from_client.read(&mut packet).await?;
                    if n == 0 {
                        return Ok::<_, std::io::Error>(());
                    }
                    let asked = packet[..n].windows(ASKED.len()).position(|w| w == ASKED);
                    if let Some(at) = asked {
                        if late {
                            tokio::time::sleep(Duration::from_millis(2500)).await;
                        } else {
                            packet[at..at + ASKED.len()].copy_from_slice(b"@@hostnope");
                        }
                    }
                    to_server.write_all(&packet[..n]).await?;
                }
            });
        }
    });
    here
}

/// The question is only for the bar.
#[tokio::test]
async fn a_server_that_does_not_say_which_it_is_opens_sessions() {
    let Some(mut cfg) = config() else {
        eprintln!("DATADAM_TEST_PORT not set — test skipped");
        return;
    };
    let port = cfg.port;
    for late in [false, true] {
        cfg.port = server_without_a_name(port, late).await;
        let conn = MySqlConnector.connect(&cfg).await.expect("connect");
        let session = conn.open_session().await;
        let session = session.unwrap_or_else(|e| panic!("late: {late}: {e}"));
        let sets = session.execute("SELECT 1", None, 1).await.unwrap();
        assert_eq!(sets[0].rows.row(0).unwrap()[0].to_clipboard(), "1");
        assert!(!session.in_transaction().await.unwrap());
        session.current_database().await.expect_err("not known");
        session.close().await.unwrap();
    }
    // A server that is not there is still an error.
    cfg.port = port;
    let conn = MySqlConnector.connect(&cfg).await.expect("connect");
    let session = conn.open_session().await.expect("session");
    session.current_database().await.expect("known again");
}

/// What the user's next statement sees of the one before is the same as after
/// the check of the session, which every run has had for longer.
#[tokio::test]
async fn asking_for_the_database_leaves_no_trace_in_the_session() {
    let Some(cfg) = config() else {
        eprintln!("DATADAM_TEST_PORT not set — test skipped");
        return;
    };
    let conn = MySqlConnector.connect(&cfg).await.expect("connect");
    conn.execute(
        "DROP DATABASE IF EXISTS datadam_trace; CREATE DATABASE datadam_trace;
         CREATE TABLE datadam_trace.t (id INT AUTO_INCREMENT PRIMARY KEY, s TEXT);
         INSERT INTO datadam_trace.t (s) VALUES ('a'), ('b'), ('c'), ('d');",
        None,
        1,
    )
    .await
    .expect("setup");
    let s = conn.open_session().await.expect("session");
    let texts = |rows: &Rows| -> Vec<Vec<String>> {
        let row = |row: &[Cell]| row.iter().map(Cell::to_clipboard).collect();
        off_ui(|off| rows.iter(off).map(row).collect())
    };
    let run = async |sql: &str| {
        let sets = s.execute(sql, Some("datadam_trace"), 100).await;
        let sets = sets.unwrap_or_else(|e| panic!("{sql}: {e}"));
        let last = sets.last().unwrap();
        texts(&last.rows)
    };
    let read = async |sql: &str| {
        // Not through `run`: that chooses the database first.
        let sets = s.execute(sql, None, 100).await.unwrap();
        texts(&sets[0].rows)
    };
    for statement in [
        "SELECT SQL_CALC_FOUND_ROWS id FROM t LIMIT 1",
        "SELECT id FROM t LIMIT 3",
        "UPDATE t SET s = CONCAT(s, 'x') WHERE id < 3",
        "INSERT INTO t (id, s) VALUES (LAST_INSERT_ID(77), 'e') ON DUPLICATE KEY UPDATE s = 'f'",
        "SELECT CAST('zz' AS SIGNED)",
        "DROP TABLE IF EXISTS not_there",
    ] {
        for question in [
            "SELECT FOUND_ROWS()",
            "SELECT ROW_COUNT()",
            "SELECT LAST_INSERT_ID()",
            "SELECT @@warning_count, @@error_count",
            "SHOW WARNINGS",
            "SHOW SESSION STATUS LIKE 'Last_query_cost'",
        ] {
            run(statement).await;
            s.in_transaction().await.unwrap();
            let without = read(question).await;
            run(statement).await;
            s.in_transaction().await.unwrap();
            let now = s.current_database().await.unwrap();
            assert_eq!(now.as_deref(), Some("datadam_trace"));
            let with = read(question).await;
            assert_eq!(with, without, "{question} after {statement}");
        }
    }
    s.close().await.unwrap();
    conn.execute("DROP DATABASE datadam_trace", None, 1)
        .await
        .unwrap();
}

/// The answer comes from another connection, so it must be about this one.
#[tokio::test]
async fn each_session_says_its_own_database() {
    let Some(mut cfg) = config() else {
        eprintln!("DATADAM_TEST_PORT not set — test skipped");
        return;
    };
    cfg.mode = ConnectionMode::ReadOnly;
    let conn = MySqlConnector.connect(&cfg).await.expect("connect");
    let a = conn.open_session().await.expect("session");
    let b = conn.open_session().await.expect("session");
    a.execute("USE mysql", None, 1).await.unwrap();
    b.execute("USE information_schema", None, 1).await.unwrap();
    let (a_now, b_now) = tokio::join!(a.current_database(), b.current_database());
    assert_eq!(a_now.unwrap().as_deref(), Some("mysql"));
    assert_eq!(b_now.unwrap().as_deref(), Some("information_schema"));

    // The server ended it: not "in no database".
    let id = b.execute("SELECT CONNECTION_ID()", None, 1).await.unwrap();
    let id = id[0].rows.row(0).unwrap()[0].to_clipboard();
    conn.execute(&format!("KILL {id}"), None, 1).await.unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    b.current_database().await.expect_err("a killed session");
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
        text(grid[0].rows.row(0).unwrap()),
        "fetched row matches the grid"
    );
    conn.execute("DROP DATABASE datadam_dates", None, 1)
        .await
        .unwrap();
}

/// A foreign key in one line: `orders.customer_id -> shop.customer.id`.
fn arrow(k: &ForeignKey) -> String {
    format!(
        "{}.{} -> {}.{}.{}",
        k.table,
        k.columns.join("+"),
        k.ref_database,
        k.ref_table,
        k.ref_columns.join("+")
    )
}

fn row_key(parts: &[(&str, &str)]) -> RowKey {
    RowKey(
        parts
            .iter()
            .map(|(c, v)| (c.to_string(), v.to_string()))
            .collect(),
    )
}

const LIMIT: Duration = Duration::from_secs(10);

#[tokio::test]
async fn relations_of_a_table() {
    let Some(cfg) = config() else { return };
    let conn = MySqlConnector.connect(&cfg).await.expect("connect");
    conn.execute(
        "DROP DATABASE IF EXISTS datadam_rel2; DROP DATABASE IF EXISTS datadam_rel;
         CREATE DATABASE datadam_rel; CREATE DATABASE datadam_rel2;
         USE datadam_rel;
         CREATE TABLE customer (id INT PRIMARY KEY);
         CREATE TABLE orders (id INT PRIMARY KEY, customer_id INT,
             CONSTRAINT o_customer FOREIGN KEY (customer_id) REFERENCES customer (id));
         CREATE TABLE order_line (pos INT, order_id INT, PRIMARY KEY (order_id, pos),
             CONSTRAINT l_order FOREIGN KEY (order_id) REFERENCES orders (id));
         -- The key columns in another order than in the table.
         CREATE TABLE remark (pos INT, order_id INT,
             CONSTRAINT r_line FOREIGN KEY (order_id, pos) REFERENCES order_line (order_id, pos));
         CREATE TABLE person (id INT PRIMARY KEY, boss INT,
             CONSTRAINT p_boss FOREIGN KEY (boss) REFERENCES person (id));
         CREATE VIEW order_view AS SELECT * FROM orders;
         CREATE TABLE datadam_rel2.refund (id INT PRIMARY KEY, order_id INT,
             CONSTRAINT f_order FOREIGN KEY (order_id) REFERENCES datadam_rel.orders (id));",
        None,
        10,
    )
    .await
    .expect("setup");

    let relations = async |table: &str| {
        let r = conn.table_relations("datadam_rel", table, LIMIT).await;
        let r = r.unwrap_or_else(|e| panic!("{table}: {e}"));
        let outgoing: Vec<_> = r.outgoing.iter().map(arrow).collect();
        let incoming: Vec<_> = r
            .incoming
            .iter()
            .map(|i| format!("{}: {}", i.database, arrow(&i.key)))
            .collect();
        (r.primary_key, outgoing, incoming)
    };
    let (key, outgoing, incoming) = relations("orders").await;
    assert_eq!(key, ["id"]);
    assert_eq!(outgoing, ["orders.customer_id -> datadam_rel.customer.id"]);
    assert_eq!(
        incoming,
        [
            "datadam_rel: order_line.order_id -> datadam_rel.orders.id",
            "datadam_rel2: refund.order_id -> datadam_rel.orders.id",
        ]
    );

    let (key, _, incoming) = relations("order_line").await;
    assert_eq!(key, ["order_id", "pos"], "in key order");
    assert_eq!(
        incoming,
        ["datadam_rel: remark.order_id+pos -> datadam_rel.order_line.order_id+pos"]
    );

    let (key, outgoing, incoming) = relations("remark").await;
    assert_eq!((key.len(), outgoing.len(), incoming.len()), (0, 1, 0));

    let (_, outgoing, incoming) = relations("person").await;
    assert_eq!(outgoing, ["person.boss -> datadam_rel.person.id"]);
    assert_eq!(
        incoming,
        ["datadam_rel: person.boss -> datadam_rel.person.id"]
    );

    let (key, outgoing, incoming) = relations("order_view").await;
    assert_eq!((key.len(), outgoing.len(), incoming.len()), (0, 0, 0));

    conn.execute(
        "DROP DATABASE datadam_rel2; DROP DATABASE datadam_rel",
        None,
        10,
    )
    .await
    .unwrap();
}

/// On most Linux servers `Item` and `item` are two tables, while MariaDB's
/// catalog compares names without looking at case.
#[tokio::test]
async fn relations_tell_tables_apart_by_case() {
    let Some(cfg) = config() else { return };
    let conn = MySqlConnector.connect(&cfg).await.expect("connect");
    let sets = conn
        .execute("SELECT @@lower_case_table_names", None, 1)
        .await
        .unwrap();
    if sets[0].rows.row(0).unwrap()[0].to_clipboard() != "0" {
        eprintln!("This server ignores case in table names — test skipped");
        return;
    }
    conn.execute(
        "DROP DATABASE IF EXISTS datadam_case; CREATE DATABASE datadam_case; USE datadam_case;
         CREATE TABLE item (id INT PRIMARY KEY);
         CREATE TABLE Item (nr INT PRIMARY KEY);
         CREATE TABLE a (item INT, CONSTRAINT a_item FOREIGN KEY (item) REFERENCES item (id));
         CREATE TABLE b (item INT, CONSTRAINT b_item FOREIGN KEY (item) REFERENCES Item (nr));",
        None,
        10,
    )
    .await
    .expect("setup");
    for (table, key, from) in [("item", "id", "a"), ("Item", "nr", "b")] {
        let r = conn
            .table_relations("datadam_case", table, LIMIT)
            .await
            .unwrap();
        assert_eq!(r.primary_key, [key], "{table}");
        let tables: Vec<_> = r.incoming.iter().map(|i| i.key.table.as_str()).collect();
        assert_eq!(tables, [from], "{table}");
    }
    conn.execute("DROP DATABASE datadam_case", None, 10)
        .await
        .unwrap();
}

#[tokio::test]
async fn referring_rows_are_limited() {
    const DB: &str = "datadam_refer";
    let Some(cfg) = config() else { return };
    let conn = MySqlConnector.connect(&cfg).await.expect("connect");
    conn.execute(
        "DROP DATABASE IF EXISTS datadam_refer; CREATE DATABASE datadam_refer; USE datadam_refer;
         CREATE TABLE line (id INT PRIMARY KEY, order_id INT, KEY (order_id));
         INSERT INTO line VALUES (1,5),(2,5),(3,5),(4,5),(5,5),(6,5),(7,5),(8,6),(9,NULL);
         CREATE TABLE `odd ``name` (`the ``key` VARCHAR(20), y INT, long_text MEDIUMTEXT);
         INSERT INTO `odd ``name` VALUES
             ('it''s \\\\', 1, REPEAT('é', 10001)), ('it''s \\\\', 2, 'x'), ('other', 1, 'x');",
        None,
        10,
    )
    .await
    .expect("setup");

    let five = row_key(&[("order_id", "5")]);
    let found = conn
        .fetch_referring(DB, "line", &five, 5, LIMIT)
        .await
        .unwrap();
    assert_eq!((found.rows.len(), found.truncated), (5, true));
    let names: Vec<_> = found.columns.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["id", "order_id"]);
    assert_eq!(
        found.columns[1].origin,
        Some(ColumnOrigin {
            database: DB.into(),
            table: "line".into(),
            column: "order_id".into()
        })
    );
    let found = conn
        .fetch_referring(DB, "line", &five, 7, LIMIT)
        .await
        .unwrap();
    assert_eq!((found.rows.len(), found.truncated), (7, false));

    let none = conn
        .fetch_referring(DB, "line", &row_key(&[("order_id", "99")]), 5, LIMIT)
        .await
        .unwrap();
    assert_eq!((none.rows.len(), none.truncated), (0, false));
    assert_eq!(none.columns.len(), 2, "the columns are known without rows");

    // A text key and a composite one, with names and values to quote.
    let odd = async |parts: &[(&str, &str)]| {
        let found = conn
            .fetch_referring(DB, "odd `name", &row_key(parts), 5, LIMIT)
            .await;
        found.unwrap().rows
    };
    assert_eq!(odd(&[("the `key", "it's \\")]).await.len(), 2);
    let both = odd(&[("the `key", "it's \\"), ("y", "1")]).await;
    assert_eq!(both.len(), 1);
    assert_eq!(
        both[0][2].to_clipboard(),
        "é".repeat(10_000) + "…",
        "cut as in the grid"
    );

    conn.execute("DROP DATABASE datadam_refer", None, 10)
        .await
        .unwrap();
}

/// The pool closes a connection after use, so these five get new ones. Should
/// it ever keep some, those are used first, and one of the five gets the
/// connection of the lookup before it.
async fn no_limit_is_left(conn: &Arc<dyn Database>) {
    let calls: Vec<_> = (0..5)
        .map(|_| {
            let conn = conn.clone();
            tokio::spawn(async move {
                conn.execute(
                    "SELECT SLEEP(2), @@lock_wait_timeout = @@GLOBAL.lock_wait_timeout",
                    None,
                    1,
                )
                .await
            })
        })
        .collect();
    for call in calls {
        let sets = call.await.unwrap().expect("no time limit is left");
        let row = &sets[0].rows.row(0).unwrap();
        // SLEEP gives 1 when it was interrupted.
        assert_eq!(row[0].to_clipboard(), "0");
        assert_eq!(row[1].to_clipboard(), "1", "lock_wait_timeout is back");
    }
}

#[tokio::test]
async fn time_limit_stops_the_query_on_the_server() {
    const DB: &str = "datadam_slow";
    let Some(cfg) = config() else { return };
    let conn = MySqlConnector.connect(&cfg).await.expect("connect");
    conn.execute(
        "DROP DATABASE IF EXISTS datadam_slow; CREATE DATABASE datadam_slow; USE datadam_slow;
         CREATE TABLE t (id INT, fk INT); INSERT INTO t VALUES (1,1),(2,1),(3,1);
         -- An interrupted SLEEP gives 1, so no row comes through.
         CREATE VIEW slow_view AS SELECT id, fk FROM t WHERE SLEEP(20) = 0;",
        None,
        10,
    )
    .await
    .expect("setup");
    let mut read_only = cfg.clone();
    read_only.mode = ConnectionMode::ReadOnly;
    let read_only = MySqlConnector.connect(&read_only).await.expect("connect");

    let key = row_key(&[("fk", "1")]);
    let second = Duration::from_secs(1);
    let start = Instant::now();
    let (a, b, c) = tokio::join!(
        conn.fetch_referring(DB, "slow_view", &key, 5, second),
        conn.fetch_referenced(DB, "slow_view", &key, Some(second)),
        read_only.fetch_referring(DB, "slow_view", &key, 5, second),
    );
    let took = start.elapsed();
    let errors = [a.unwrap_err(), b.unwrap_err(), c.unwrap_err()];
    for e in errors {
        assert!(matches!(e, DbError::TimedOut(_)), "{e:?}");
    }
    assert!(took >= second && took < 3 * second, "{took:?}");

    let sets = conn
        .execute(
            "SELECT COUNT(*) FROM information_schema.PROCESSLIST \
             WHERE INFO LIKE '%slow_view%' AND ID <> CONNECTION_ID()",
            None,
            1,
        )
        .await
        .unwrap();
    assert_eq!(sets[0].rows.row(0).unwrap()[0].to_clipboard(), "0");
    tokio::join!(no_limit_is_left(&conn), no_limit_is_left(&read_only));

    // Any other failure stays what it was.
    let e = conn
        .fetch_referring(DB, "no_such_table", &key, 5, second)
        .await
        .unwrap_err();
    assert!(matches!(e, DbError::Query(_)), "{e:?}");

    conn.execute("DROP DATABASE datadam_slow", None, 10)
        .await
        .unwrap();
}

/// An `ALTER TABLE` that waits for a transaction holds up everyone who comes
/// after it, already when their statement is prepared.
#[tokio::test]
async fn time_limit_covers_waiting_for_a_lock() {
    const DB: &str = "datadam_lock";
    let Some(cfg) = config() else { return };
    let conn = MySqlConnector.connect(&cfg).await.expect("connect");
    conn.execute(
        "DROP DATABASE IF EXISTS datadam_lock; CREATE DATABASE datadam_lock; USE datadam_lock;
         CREATE TABLE t (id INT PRIMARY KEY, fk INT); INSERT INTO t VALUES (1,1);",
        None,
        10,
    )
    .await
    .expect("setup");
    let reader = conn.open_session().await.unwrap();
    reader.begin().await.unwrap();
    reader
        .execute("SELECT * FROM t", Some(DB), 10)
        .await
        .unwrap();
    let alter = {
        let conn = conn.clone();
        tokio::spawn(async move {
            conn.execute("ALTER TABLE t ADD COLUMN c INT", Some(DB), 1)
                .await
        })
    };
    for _ in 0..50 {
        let waits = conn
            .execute(
                "SELECT COUNT(*) FROM information_schema.PROCESSLIST \
                 WHERE DB = 'datadam_lock' AND STATE LIKE 'Waiting for table metadata lock%'",
                None,
                1,
            )
            .await
            .unwrap();
        if waits[0].rows.row(0).unwrap()[0].to_clipboard() != "0" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    let start = Instant::now();
    let key = row_key(&[("fk", "1")]);
    let result = tokio::time::timeout(
        Duration::from_secs(5),
        conn.fetch_referring(DB, "t", &key, 5, Duration::from_secs(1)),
    )
    .await;
    let took = start.elapsed();
    reader.rollback().await.unwrap();
    alter.await.unwrap().expect("alter");
    let e = result.expect("stops by itself").unwrap_err();
    assert!(matches!(e, DbError::TimedOut(_)), "{e:?}");
    assert!(took < Duration::from_secs(3), "{took:?}");
    no_limit_is_left(&conn).await;

    reader.close().await.unwrap();
    conn.execute("DROP DATABASE datadam_lock", None, 10)
        .await
        .unwrap();
}

/// The first server says where its socket is, and on this computer another one
/// answers there. Rows of that one would be shown, and deleted, as if they were
/// of the server in the settings.
#[cfg(unix)]
#[tokio::test]
async fn never_goes_to_another_server_through_a_socket() {
    use tokio::net::{TcpStream, UnixListener};

    let other_port = std::env::var("DATADAM_TEST_OTHER_PORT").ok();
    let (Some(cfg), Some(other_port)) = (config(), other_port) else {
        eprintln!("DATADAM_TEST_OTHER_PORT not set — test skipped");
        return;
    };
    let mut other_cfg = cfg.clone();
    other_cfg.port = other_port.parse().expect("a port");
    let other = MySqlConnector.connect(&other_cfg).await.expect("connect");
    let first = MySqlConnector.connect(&cfg).await.expect("connect");
    let name = async |conn: &Arc<dyn Database>| {
        let sets = conn.execute("SELECT name FROM datadam_where.t", None, 9);
        sets.await.unwrap()[0].rows.row(0).unwrap()[0].to_clipboard()
    };
    let socket = first.execute("SELECT @@socket", None, 1).await.unwrap();
    let socket = socket[0].rows.row(0).unwrap()[0].to_clipboard();
    for (conn, name) in [(&first, "first"), (&other, "other")] {
        let setup = format!(
            "DROP DATABASE IF EXISTS datadam_where; CREATE DATABASE datadam_where;
             CREATE TABLE datadam_where.t (id INT PRIMARY KEY, name TEXT);
             INSERT INTO datadam_where.t VALUES (12, '{name}')"
        );
        conn.execute(&setup, None, 1).await.expect("setup");
    }

    let listener = UnixListener::bind(&socket).expect("a socket path that is free here");
    let to_other = tokio::spawn(async move {
        while let Ok((mut from, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut to = TcpStream::connect(("127.0.0.1", other_cfg.port)).await?;
                tokio::io::copy_bidirectional(&mut from, &mut to).await
            });
        }
    });
    let mut seen = Vec::new();
    for host in ["127.0.0.1", "localhost"] {
        let mut cfg = cfg.clone();
        cfg.host = host.into();
        let conn = MySqlConnector.connect(&cfg).await.expect("connect");
        seen.push(name(&conn).await);
        let session = conn.open_session().await.unwrap();
        let sets = session.execute("SELECT name FROM datadam_where.t", None, 1);
        seen.push(sets.await.unwrap()[0].rows.row(0).unwrap()[0].to_clipboard());
        session.close().await.unwrap();
    }
    // The reviewer's case: a row deleted on the wrong server.
    let conn = MySqlConnector.connect(&cfg).await.expect("connect");
    let delete = RowEdit::Delete {
        database: "datadam_where".into(),
        table: "t".into(),
        key: RowKey(vec![("id".into(), "12".into())]),
    };
    let deleted = conn.apply_edit(&delete).await;
    to_other.abort();
    std::fs::remove_file(&socket).unwrap();

    assert_eq!(seen, ["first"; 4]);
    assert_eq!(deleted.unwrap(), 1);
    assert_eq!(name(&other).await, "other", "still there");
    for conn in [&other, &first] {
        conn.execute("DROP DATABASE datadam_where", None, 1)
            .await
            .unwrap();
    }
}

/// MySQL and MariaDB differ in their words and in the place they give, so what
/// is marked has to come from the server itself.
#[tokio::test]
async fn mistakes_are_found_in_the_sql() {
    const DB: &str = "datadam_mistakes";
    let Some(cfg) = config() else { return };
    let conn = MySqlConnector.connect(&cfg).await.expect("connect");
    let setup = "DROP DATABASE IF EXISTS datadam_mistakes; CREATE DATABASE datadam_mistakes; \
                 USE datadam_mistakes; CREATE TABLE category (id INT PRIMARY KEY); \
                 CREATE TABLE item (id INT PRIMARY KEY, name VARCHAR(9) NOT NULL, \
                 category_id INT, created DATETIME); INSERT INTO category VALUES (1)";
    conn.execute(setup, None, 1).await.expect("setup");
    let long = "x".repeat(90);
    let long = format!("SELECT 1;\nSELECT id, name\nFORM item WHERE name = '{long}'");
    // The SQL, what is marked, and a part of the tip.
    let cases = [
        (
            "SELECT * FROM item WHERE YEAR(item.created) == YEAR(NOW())",
            "==",
            "one =",
        ),
        ("SELECT 'é€😀' AS a,\n  1 == 1", "==", "one ="),
        (
            "SELECT 1;\nSELECT *\nFROM item\nWHERE id == 1;\nSELECT 3",
            "==",
            "one =",
        ),
        ("SELECT id, name, FROM item", ",", "too many before FROM"),
        ("SELCT * FROM item", "SELCT", "SELECT"),
        ("SELECT * FROM item WEHRE id = 1", "WEHRE", "WHERE"),
        (long.as_str(), "FORM", "FROM"),
        ("SELECT * FROM item WHERE (id = 1", "(", "never closed"),
        ("SELECT * FROM item WHERE name = 'ball", "'", "never closed"),
        ("SELECT * FROM item WHERE", "", ""),
        ("SELECT * FROM order WHERE id = 1", "order", "`order`"),
        ("SELECT nme FROM item", "nme", ""),
        ("SELECT id * 2 AS d FROM item WHERE d = 1", "d", "HAVING"),
        ("SELECT i.nme FROM item i", "i.nme", ""),
        ("SELECT * FROM itm", "itm", ""),
        ("SELECT foo(id) FROM item", "foo", ""),
        (
            "SELECT id FROM item JOIN category ON category_id = category.id",
            "id",
            "table.column",
        ),
        ("INSERT INTO item (id, name) VALUES (6, NULL)", "name", ""),
    ];
    for (sql, marked, tip) in cases {
        let e = conn.execute(sql, Some(DB), 1).await.expect_err(sql);
        let DbError::Query(e) = e else {
            panic!("{sql}: {e:?}");
        };
        assert!(!e.message.contains("ERROR"), "{sql}: {e}");
        let script = off_ui(|off| Script::analyse(DriverKind::MySql.dialect(), sql, off));
        let failure = off_ui(|off| Failure::new(script.into(), e.clone(), off));
        let explained = failure.explained;
        let place = explained.place.clone().map(|place| &sql[place]);
        assert_eq!(place, Some(marked), "{sql}: {e}");
        let said = explained.tip.unwrap_or_default();
        assert_eq!(tip.is_empty(), said.is_empty(), "{sql}: {said}");
        assert!(said.contains(tip), "{sql}: {said}");
    }
    let sql = "INSERT INTO category VALUES (1)";
    let e = conn.execute(sql, Some(DB), 1).await.unwrap_err();
    let once = e.to_string().matches("Duplicate entry").count();
    assert_eq!(once, 1, "{e}");
    conn.execute("DROP DATABASE datadam_mistakes", None, 1)
        .await
        .unwrap();
}

/// The server stops after the rows that are shown, but never does less of
/// anything else.
#[tokio::test]
async fn the_server_limits_the_rows() {
    let Some(cfg) = config() else {
        eprintln!("DATADAM_TEST_PORT not set — test skipped");
        return;
    };
    let conn = MySqlConnector.connect(&cfg).await.expect("connect");
    let session = conn.open_session().await.unwrap();
    let run = async |sql: &str| {
        let sets = session.execute(sql, None, 3).await;
        sets.unwrap_or_else(|e| panic!("{sql}: {e}"))
    };
    run(
        "DROP DATABASE IF EXISTS datadam_limit; CREATE DATABASE datadam_limit; \
         USE datadam_limit; CREATE TABLE t (id INT PRIMARY KEY, a INT); \
         INSERT INTO t VALUES (1,0),(2,0),(3,0),(4,0),(5,0),(6,0),(7,0),(8,0)",
    )
    .await;

    for sql in ["SELECT * FROM t", "SELECT id FROM t UNION SELECT 9 FROM t"] {
        let set = run(sql).await.remove(0);
        assert_eq!((set.rows.len(), set.truncated), (3, true), "{sql}");
    }
    let set = run("SELECT * FROM t WHERE id < 4").await.remove(0);
    assert_eq!((set.rows.len(), set.truncated), (3, false));
    // Billions of rows, if the server went on.
    let many = ["t"; 11]
        .iter()
        .enumerate()
        .map(|(i, t)| format!("{t} t{i}"))
        .collect::<Vec<_>>()
        .join(", ");
    for limit in ["", "LIMIT 2000000000", "LIMIT 5, 2000000000"] {
        let sql = format!("SELECT t0.id FROM {many} {limit}");
        let set = run(&sql).await.remove(0);
        assert_eq!((set.rows.len(), set.truncated), (3, true), "{limit}");
    }
    // An export gets all of them, in parts, up to a LIMIT of its own.
    struct Count(Vec<usize>);
    impl RowSink for Count {
        fn rows(&mut self, part: &ResultSet) -> Result<(), ExportError> {
            assert_eq!(part.columns.len(), 1);
            self.0.push(part.rows.len());
            Ok(())
        }
    }
    for (limit, expect) in [("LIMIT 2500", vec![1000, 1000, 500]), ("LIMIT 0", vec![0])] {
        let mut count = Count(Vec::new());
        let sql = format!("SELECT t0.id FROM {many} {limit}");
        session.read_all(&sql, None, &mut count).await.unwrap();
        assert_eq!(count.0, expect);
    }
    // The first ones are there to look at before the rest is in.
    let first = FirstRows::default();
    let sql = format!("DO 1; SELECT t0.id FROM {many}; SELECT 1");
    let sets = session.run(&sql, None, 1000, &first).await.unwrap();
    let early = first.take().expect("rows");
    assert_eq!((early.columns.len(), early.rows.len()), (1, 200));
    assert_eq!((sets[1].rows.len(), sets[1].truncated), (1000, true));

    let count = async |sql: &str| match &run(sql).await.last().unwrap().rows.row(0).unwrap()[0] {
        Cell::Text(n) => n.clone(),
        other => panic!("unexpected: {other:?}"),
    };
    for (sql, expect) in [
        ("SELECT COUNT(*) FROM (SELECT * FROM t) x", "8"),
        (
            "CREATE TABLE u AS SELECT * FROM t; SELECT COUNT(*) FROM u",
            "8",
        ),
        (
            "INSERT INTO u SELECT id + 10, a FROM t; SELECT COUNT(*) FROM u",
            "16",
        ),
        (
            "UPDATE u SET a = 1 WHERE id IN (SELECT id FROM t); SELECT SUM(a) FROM u",
            "8",
        ),
        (
            "DELETE FROM u WHERE id IN (SELECT id FROM t); SELECT COUNT(*) FROM u",
            "8",
        ),
        ("SELECT * FROM t; SELECT FOUND_ROWS()", "8"),
    ] {
        assert_eq!(count(sql).await, expect, "{sql}");
    }

    // A locking read locks all its rows: another session can't have the last.
    session.begin().await.unwrap();
    run("SELECT * FROM t FOR UPDATE").await;
    let other = conn.open_session().await.unwrap();
    let locked = other
        .execute(
            "SET innodb_lock_wait_timeout = 1; UPDATE t SET a = 5 WHERE id = 8",
            Some("datadam_limit"),
            3,
        )
        .await;
    assert!(locked.is_err(), "{locked:?}");
    session.rollback().await.unwrap();
    run("DROP DATABASE datadam_limit").await;
    other.close().await.unwrap();
    session.close().await.unwrap();
}

/// Two sessions and a database with 30 rows in `groot`, and functions that a
/// limit or a second run would harm. `None` without a server.
async fn with_functions(name: &str) -> Option<[Arc<dyn Session>; 2]> {
    let Some(cfg) = config() else {
        eprintln!("DATADAM_TEST_PORT not set — test skipped");
        return None;
    };
    let conn = MySqlConnector.connect(&cfg).await.expect("connect");
    let session = conn.open_session().await.unwrap();
    let values: Vec<String> = (1..=30).map(|n| format!("({n})")).collect();
    let values = values.join(", ");
    for sql in [
        &format!("DROP DATABASE IF EXISTS {name}; CREATE DATABASE {name}; USE {name}"),
        "CREATE TABLE groot (id INT PRIMARY KEY); CREATE TABLE log (id INT)",
        &format!("INSERT INTO groot VALUES {values}"),
        "CREATE FUNCTION telcur() RETURNS INT READS SQL DATA BEGIN \
           DECLARE n, x INT DEFAULT 0; DECLARE klaar INT DEFAULT 0; \
           DECLARE c CURSOR FOR SELECT id FROM groot; \
           DECLARE CONTINUE HANDLER FOR NOT FOUND SET klaar = 1; \
           OPEN c; \
           lus: LOOP FETCH c INTO x; IF klaar THEN LEAVE lus; END IF; SET n = n + 1; END LOOP; \
           CLOSE c; RETURN n; END",
        "CREATE FUNCTION schrijf(x INT) RETURNS INT DETERMINISTIC MODIFIES SQL DATA BEGIN \
           INSERT INTO log VALUES (x); RETURN x; END",
        "CREATE VIEW telt AS SELECT id, telcur() AS n FROM groot; \
         CREATE VIEW schrijft AS SELECT schrijf(id) AS id FROM groot",
    ] {
        let done = session.execute(sql, None, 1).await;
        done.unwrap_or_else(|e| panic!("{sql}: {e}"));
    }
    let other = conn.open_session().await.unwrap();
    other
        .execute(&format!("USE {name}"), None, 1)
        .await
        .unwrap();
    Some([session, other])
}

/// The first value of the last result.
async fn value(session: &Arc<dyn Session>, sql: &str) -> String {
    let sets = session.execute(sql, None, 3).await;
    let sets = sets.unwrap_or_else(|e| panic!("{sql}: {e}"));
    sets.last().unwrap().rows.cell(0, 0).unwrap().to_clipboard()
}

async fn drop_with_functions(name: &str, [session, other]: [Arc<dyn Session>; 2]) {
    let drop = format!("DROP DATABASE {name}");
    session.execute(&drop, None, 1).await.unwrap();
    session.close().await.unwrap();
    other.close().await.unwrap();
}

struct All(usize);

impl RowSink for All {
    fn rows(&mut self, part: &ResultSet) -> Result<(), ExportError> {
        self.0 += part.rows.len();
        Ok(())
    }
}

/// What core takes for built in has to be so on this server, or a function of
/// the user goes by that name.
#[tokio::test]
async fn the_known_functions_are_built_in() {
    let name = "datadam_known";
    let Some([session, other]) = with_functions(name).await else {
        return;
    };
    let version = value(&session, "SELECT VERSION()").await.to_lowercase();
    let server = match version.contains("mariadb") {
        true => DriverKind::MariaDb,
        false => DriverKind::MySql,
    };
    let missing = async |function: &str| {
        // Without the right arguments MariaDB does not know these.
        let sql = match function {
            "point" => "SELECT POINT(1, 2)",
            "linestring" => "SELECT LINESTRING(POINT(1, 2), POINT(3, 4))",
            "polygon" => "SELECT POLYGON(NULL)",
            "json_table" => "SELECT * FROM JSON_TABLE('[1]', '$[*]' COLUMNS (a INT PATH '$')) x",
            function => &format!("SELECT {function}()"),
        };
        let code = match session.execute(sql, None, 1).await {
            Err(DbError::Query(e)) => e.code,
            Err(e) => panic!("{function}: {e}"),
            Ok(_) => None,
        };
        // "FUNCTION x does not exist", in two ways.
        matches!(code.as_deref(), Some("1305" | "1630"))
    };
    assert!(missing("mine").await && missing("nvl3").await);
    let mut own = Vec::new();
    for function in known_functions(server) {
        if missing(function).await {
            own.push(function);
        }
    }
    assert!(own.is_empty(), "{own:?}");
    drop_with_functions(name, [session, other]).await;
}

#[tokio::test]
async fn a_stored_function_never_sees_the_limit() {
    let name = "datadam_no_limit";
    let Some([session, other]) = with_functions(name).await else {
        return;
    };
    for sql in [
        "SELECT telcur()",
        "SELECT telcur() AS geteld, (SELECT COUNT(*) FROM groot) AS echt",
        "SELECT n FROM telt",
        "SELECT n FROM telt ORDER BY id LIMIT 20",
        "SELECT 1; SELECT n FROM telt",
        "SELECT * FROM groot; SELECT MAX(n) FROM telt; SELECT telcur() FROM groot",
    ] {
        assert_eq!(value(&session, sql).await, "30", "{sql}");
    }
    let sets = session
        .execute("SELECT n FROM telt", None, 3)
        .await
        .unwrap();
    assert_eq!((sets[0].rows.len(), sets[0].truncated), (3, true));
    let sets = session.run_again("SELECT n FROM telt", None, 5).await;
    let set = sets.unwrap().remove(0);
    assert_eq!((set.rows.len(), set.truncated), (5, true));
    assert_eq!(set.rows.cell(0, 0).unwrap().to_clipboard(), "30");

    // Neither does the user's own setting go away.
    value(&session, "SET sql_select_limit = 2; SELECT 1").await;
    let sets = session.execute("SELECT id FROM groot", None, 9).await;
    assert_eq!(sets.unwrap()[0].rows.len(), 9, "a LIMIT goes first");
    let kept = value(&session, "SELECT @@sql_select_limit").await;
    assert_eq!(kept, "2");
    drop_with_functions(name, [session, other]).await;
}

/// All rows are all rows, also when the user or the server has a limit for
/// each query: the grid does not follow that one either.
#[tokio::test]
async fn all_rows_come_whatever_the_limit_of_the_session_is() {
    let name = "datadam_all_rows";
    let Some([session, other]) = with_functions(name).await else {
        return;
    };
    let set = "SET sql_select_limit = 20";
    session.execute(set, None, 1).await.unwrap();
    for (sql, expect) in [
        ("SELECT id FROM groot ORDER BY id", 30),
        ("SELECT id FROM groot -- all", 30),
        ("SELECT id FROM groot; ", 30),
        ("SELECT id FROM groot UNION ALL SELECT id FROM groot", 60),
        ("WITH x AS (SELECT id FROM groot) SELECT id FROM x", 30),
        ("SELECT n FROM telt", 30),
        // Those of the user stay.
        ("SELECT id FROM groot LIMIT 25", 25),
        ("SELECT id FROM groot LIMIT 4, 7", 7),
        ("SELECT id FROM groot LIMIT 25 OFFSET 28", 2),
        ("(SELECT id FROM groot LIMIT 5)", 5),
    ] {
        let mut all = All(0);
        session.read_all(sql, None, &mut all).await.unwrap();
        assert_eq!(all.0, expect, "{sql}");
        let sets = session.run_again(sql, None, 100).await.unwrap();
        assert_eq!(sets[0].rows.len(), expect, "the grid: {sql}");
        let kept = value(&session, "SELECT @@sql_select_limit").await;
        assert_eq!(kept, "20", "{sql}");
    }
    drop_with_functions(name, [session, other]).await;
}

/// With `NO_BACKSLASH_ESCAPES` all of `'\'' -- '` is one string, and else its
/// end is a comment: a `LIMIT` before that would then be in the string.
#[tokio::test]
async fn a_limit_never_gets_into_a_string() {
    struct Text(String);
    impl RowSink for Text {
        fn rows(&mut self, part: &ResultSet) -> Result<(), ExportError> {
            off_ui(|off| {
                for row in part.rows.iter(off) {
                    self.0 += &row[0].to_clipboard();
                }
            });
            Ok(())
        }
    }
    let name = "datadam_backslash";
    let Some([session, other]) = with_functions(name).await else {
        return;
    };
    let sql = r"SELECT '\'' -- '";
    let set = "SET sql_mode = 'NO_BACKSLASH_ESCAPES'";
    session.execute(set, None, 1).await.unwrap();
    for before in ["DO 1", "SELECT 1", "SELECT wrong"] {
        let failed = session.execute(before, None, 1).await.is_err();
        assert_eq!(failed, before.contains("wrong"));
        assert_eq!(value(&session, sql).await, r"\' -- ", "{before}");
    }
    let sets = session.run_again(sql, None, 3).await.unwrap();
    assert_eq!(sets[0].rows.cell(0, 0).unwrap().to_clipboard(), r"\' -- ");
    let mut text = Text(String::new());
    session.read_all(sql, None, &mut text).await.unwrap();
    assert_eq!(text.0, r"\' -- ");
    drop_with_functions(name, [session, other]).await;
}

#[tokio::test]
async fn an_unknown_function_runs_for_all_rows_once() {
    let name = "datadam_unknown";
    let Some([session, other]) = with_functions(name).await else {
        return;
    };
    let sql = "SELECT schrijf(id) FROM groot ORDER BY id";
    let sets = session.execute(sql, None, 3).await.unwrap();
    assert_eq!((sets[0].rows.len(), sets[0].truncated), (3, true));
    let logged = "SELECT CONCAT(COUNT(*), ' ', COUNT(DISTINCT id)) FROM log";
    assert_eq!(value(&other, logged).await, "30 30");

    // A variable that is assigned, and a sequence.
    let sql = "SET @n = 0; SELECT @n := @n + 1 FROM groot; SELECT @n";
    assert_eq!(value(&session, sql).await, "30");
    let version = value(&session, "SELECT VERSION()").await;
    if version.to_lowercase().contains("mariadb") {
        value(&session, "CREATE SEQUENCE s; SELECT 1").await;
        for sql in ["SELECT NEXTVAL(s)", "SELECT NEXT VALUE FOR s"] {
            let before: u32 = value(&session, "SELECT NEXTVAL(s)").await.parse().unwrap();
            let sql = format!("{sql} FROM groot");
            session.execute(&sql, None, 3).await.unwrap();
            let after: u32 = value(&session, "SELECT NEXTVAL(s)").await.parse().unwrap();
            assert_eq!(after - before, 31, "{sql}");
        }
    }
    drop_with_functions(name, [session, other]).await;
}

/// A view hides the function, so only the server can refuse it.
#[tokio::test]
async fn a_second_run_can_not_change_anything() {
    let name = "datadam_again";
    let Some([session, other]) = with_functions(name).await else {
        return;
    };
    let refused = async |sql: &str| {
        let more = session.run_again(sql, None, 3).await.unwrap_err();
        let all = session.read_all(sql, None, &mut All(0)).await.unwrap_err();
        assert_eq!(more, all, "{sql}");
        more.to_string()
    };
    let logged = async || value(&other, "SELECT COUNT(*) FROM log").await;
    let hidden = "SELECT id FROM schrijft";
    for (before, after) in [
        ("DO 1", "DO 1"),
        ("SET completion_type = 2", "SET completion_type = 0"),
        ("SET autocommit = 0", "SET autocommit = 1"),
    ] {
        session.execute(before, None, 1).await.unwrap();
        assert_eq!(refused(hidden).await, CHANGES_SOMETHING, "{before}");
        assert_eq!(logged().await, "0", "{before}");
        assert!(!session.in_transaction().await.unwrap(), "{before}");
        // Also one without a table, which never starts a transaction, and one
        // that is wrong.
        session.run_again("SELECT 1", None, 3).await.unwrap();
        session.run_again("SELECT x", None, 3).await.unwrap_err();
        let mut all = All(0);
        let sql = "SELECT id FROM groot";
        session.read_all(sql, None, &mut all).await.unwrap();
        assert_eq!(all.0, 30);
        assert!(!session.in_transaction().await.unwrap(), "{before}");
        // The session can write as before.
        let write = "INSERT INTO log VALUES (0); DELETE FROM log";
        session.execute(write, None, 1).await.unwrap();
        let commit = "COMMIT AND NO CHAIN NO RELEASE";
        session.execute(commit, None, 1).await.unwrap();
        session.execute(after, None, 1).await.unwrap();
    }

    // Tables that are locked stay so.
    session
        .execute("LOCK TABLES groot READ", None, 1)
        .await
        .unwrap();
    let sql = "SELECT id FROM groot";
    session.run_again(sql, None, 3).await.unwrap();
    let wrote = session
        .execute("INSERT INTO groot VALUES (99)", None, 1)
        .await;
    let Err(DbError::Query(e)) = wrote else {
        panic!("the lock is gone: {wrote:?}");
    };
    assert_eq!(e.code.as_deref(), Some("1099"));
    session.execute("UNLOCK TABLES", None, 1).await.unwrap();

    // In a transaction it does not run, and that stays as it is.
    session.begin().await.unwrap();
    let write = "INSERT INTO log VALUES (7)";
    session.execute(write, None, 1).await.unwrap();
    assert_eq!(refused(sql).await, IN_TRANSACTION);
    assert!(session.in_transaction().await.unwrap());
    session.commit().await.unwrap();
    assert_eq!(logged().await, "1");
    drop_with_functions(name, [session, other]).await;
}

/// The user sees the error of what they wrote, with no `LIMIT` of ours.
#[tokio::test]
async fn an_error_does_not_show_the_limit() {
    let name = "datadam_error";
    let Some([session, other]) = with_functions(name).await else {
        return;
    };
    let cfg = config().unwrap();
    let opts = mysql_async::OptsBuilder::default()
        .ip_or_hostname(cfg.host)
        .tcp_port(cfg.port)
        .user(Some(cfg.user))
        .pass(Some(cfg.password))
        .db_name(Some(name))
        .prefer_socket(false);
    let mut raw = mysql_async::Conn::new(opts).await.unwrap();
    let long = "id + ".repeat(30);
    for sql in [
        "SELECT id FROM groot WHERE id == 'x' ORDER BY id LIMIT 5000",
        "SELECT id FROM groot WHERE id == 'x' ORDER BY id LIMIT 1000",
        "SELECT id FROM groot WHERE id == 'x' ORDER BY id",
        "SELECT id FROM groot WHERE",
        "SELECT id FROM groot WHERE -- waar",
        "SELECT id\nFROM groot\nORDER",
        "SELECT id FROM groot x y",
        "SELECT id FROM groot WHERE (id = 1",
        "SELECT id == 1 FROM groot; SELECT 2",
        "SELECT 1; SELECT id FROM groot WHERE LIMIT 5000",
        &format!("SELECT id == {long} 1 FROM groot"),
        &format!("SELECT id == {} 1 LIMIT 5000", &long[..60]),
        "SELECT x FROM groot",
        "SELECT id FROM groot WHERE id = 'é' == 1",
        "TABLE x y",
    ] {
        let Err(DbError::Query(found)) = session.execute(sql, None, 1000).await else {
            panic!("no error: {sql}");
        };
        // What the server says of the text as it is.
        let expect = match raw.query_drop(sql).await {
            Err(mysql_async::Error::Server(e)) => ServerError {
                message: e.message,
                code: Some(e.code.to_string()),
                ..ServerError::default()
            },
            other => panic!("{sql}: {other:?}"),
        };
        assert_eq!(found, expect, "{sql}");
        let all = session.read_all(sql, None, &mut All(0)).await;
        assert_eq!(all, Err(DbError::Query(expect.clone())), "{sql}");
        let script = Arc::new(off_ui(|off| Script::analyse(Dialect::MySql, sql, off)));
        let explain = |said| off_ui(|off| Failure::new(script.clone(), said, off)).explained;
        let explained = explain(found);
        assert_eq!(explained, explain(expect));
        if sql.contains("==") {
            let place = explained.place.expect(sql);
            assert_eq!(&sql[place], "==", "{sql}");
            assert!(explained.tip.is_some(), "{sql}");
        }
    }
    raw.disconnect().await.unwrap();
    drop_with_functions(name, [session, other]).await;
}

/// Reading all rows is given up: before the first one, and in between. The
/// server does not go on with it.
#[tokio::test]
async fn closing_ends_a_query_that_nobody_waits_for() {
    struct Nothing;
    impl RowSink for Nothing {
        fn rows(&mut self, _: &ResultSet) -> Result<(), ExportError> {
            Ok(())
        }
    }
    let Some(cfg) = config() else {
        eprintln!("DATADAM_TEST_PORT not set — test skipped");
        return;
    };
    let conn = MySqlConnector.connect(&cfg).await.expect("connect");
    let many = "information_schema.COLLATIONS a, information_schema.COLLATIONS b, \
                information_schema.COLLATIONS c";
    let slow = "SELECT SLEEP(30) AS gone_before".to_string();
    let long = format!("SELECT a.ID AS gone_between, SLEEP(0.0001) FROM {many}");
    for (sql, mark) in [(slow, "gone_before"), (long, "gone_between")] {
        let busy = format!(
            "SELECT COUNT(*) FROM information_schema.PROCESSLIST \
             WHERE INFO LIKE '%{mark}%' AND ID <> CONNECTION_ID()"
        );
        let running = async || {
            let sets = conn.execute(&busy, None, 1).await.unwrap();
            sets[0].rows.cell(0, 0).unwrap().to_clipboard() != "0"
        };
        let session = conn.open_session().await.expect("session");
        let mut sink = Nothing;
        let read = session.read_all(&sql, None, &mut sink);
        let gave_up = tokio::time::timeout(Duration::from_secs(1), read).await;
        assert!(gave_up.is_err(), "{mark} was done already");
        assert!(running().await, "{mark}");
        let start = Instant::now();
        // It never waits for the rows, whoever else asks.
        let e = session.in_transaction().await.unwrap_err();
        assert!(matches!(e, DbError::Unreachable(_)), "{e:?}");
        session.close().await.unwrap();
        while running().await {
            assert!(start.elapsed() < Duration::from_secs(3), "{mark} goes on");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
}

/// Many rows, and one that does not fit in a packet of the protocol.
#[tokio::test]
async fn a_compressed_session_gives_the_same_rows() {
    let Some(mut cfg) = config() else {
        eprintln!("DATADAM_TEST_PORT not set — test skipped");
        return;
    };
    let sql = "WITH RECURSIVE n (i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 900)
        SELECT i, REPEAT(MD5(i), IF(i = 450, 600000, 20)) AS t FROM n";
    let mut answers = Vec::new();
    for compress in [false, true] {
        cfg.compress = compress;
        let conn = MySqlConnector.connect(&cfg).await.expect("connect");
        let session = conn.open_session().await.unwrap();
        // For the long value, which a server refuses by default.
        let larger = "SET GLOBAL max_allowed_packet = 64 * 1024 * 1024";
        conn.execute(larger, None, 1).await.unwrap();
        let session = {
            session.close().await.unwrap();
            conn.open_session().await.unwrap()
        };
        let status = "SHOW SESSION STATUS LIKE 'Compression'";
        let sets = session.execute(status, None, 10).await.unwrap();
        let on = sets[0].rows.cell(0, 1).unwrap().to_clipboard();
        assert_eq!(on, if compress { "ON" } else { "OFF" });
        // What is not for a session is never compressed.
        let sets = conn.execute(status, None, 10).await.unwrap();
        assert_eq!(sets[0].rows.cell(0, 1).unwrap().to_clipboard(), "OFF");

        struct Lengths(Vec<(String, usize, String)>);
        impl RowSink for Lengths {
            fn rows(&mut self, part: &ResultSet) -> Result<(), ExportError> {
                for row in 0..part.rows.len() {
                    let cell = |col| part.rows.cell(row, col).unwrap().to_clipboard();
                    let text = cell(1);
                    self.0.push((cell(0), text.len(), text[..32].into()));
                }
                Ok(())
            }
        }
        let mut rows = Lengths(Vec::new());
        session.read_all(sql, None, &mut rows).await.unwrap();
        assert_eq!(rows.0.len(), 900);
        assert_eq!(rows.0[449].1, 600_000 * 32);
        answers.push(rows.0);
        session.close().await.unwrap();
        conn.close().await.unwrap();
    }
    assert!(answers[0] == answers[1]);
}
