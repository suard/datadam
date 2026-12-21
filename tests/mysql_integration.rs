//! Integration test against a real MySQL or MariaDB server.
//!
//! Skipped unless `DATADAM_TEST_PORT` is set, e.g.:
//!
//! ```sh
//! docker run -d -e MARIADB_ROOT_PASSWORD=secret -p 3307:3306 mariadb:11
//! DATADAM_TEST_PORT=3307 DATADAM_TEST_PASSWORD=secret cargo test --test mysql_integration
//! ```

use datadam::config::{ConnectionConfig, DriverKind};
use datadam::db::{self, Cell, TableKind};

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
    let conn = db::connect(&cfg).await.expect("connect");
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

    conn.execute("DROP DATABASE datadam_test", None, 10)
        .await
        .unwrap();
    conn.close().await.unwrap();
}
