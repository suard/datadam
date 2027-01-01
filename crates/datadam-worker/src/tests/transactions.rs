//! Transactions of a tab.

use super::*;

#[tokio::test]
async fn begin_starts_a_transaction_before_the_sql() {
    let (db, worker, cfg) = connected().await;
    let resp = worker
        .run(execute(cfg.id, 1, "DELETE FROM t WHERE id = 1", true))
        .await;
    assert!(matches!(
        resp,
        Response::QueryDone {
            result: Ok(_),
            lost_session: false,
            ..
        }
    ));
    assert_eq!(
        executed(&db),
        ["START TRANSACTION", "DELETE FROM t WHERE id = 1"]
    );
}

#[tokio::test]
async fn commit_and_rollback_end_the_tab_transaction() {
    let (db, worker, cfg) = connected().await;
    worker
        .run(execute(cfg.id, 1, "DELETE FROM t WHERE id = 1", true))
        .await;
    let resp = worker
        .run(Request::EndTransaction {
            tab: 1,
            commit: true,
        })
        .await;
    assert!(matches!(
        resp,
        Response::TransactionEnded {
            tab: 1,
            commit: true,
            result: Ok(()),
            ..
        }
    ));
    worker
        .run(Request::EndTransaction {
            tab: 1,
            commit: false,
        })
        .await;
    assert_eq!(executed(&db)[2..], ["COMMIT", "ROLLBACK"]);
}

#[tokio::test]
async fn ending_a_transaction_without_a_session_fails() {
    let db = Arc::new(FakeDatabase::default());
    let (worker, _, _) = worker(&db);
    let resp = worker
        .run(Request::EndTransaction {
            tab: 9,
            commit: true,
        })
        .await;
    assert!(matches!(
        resp,
        Response::TransactionEnded {
            result: Err(_),
            in_transaction: Some(false),
            ..
        }
    ));
}

#[tokio::test]
async fn runs_and_endings_report_the_servers_transaction_state() {
    let (_, worker, cfg) = connected().await;
    let resp = worker
        .run(execute(cfg.id, 1, "DELETE FROM t WHERE id = 1", true))
        .await;
    assert!(matches!(
        resp,
        Response::QueryDone {
            in_transaction: Some(true),
            ..
        }
    ));
    let resp = worker
        .run(Request::EndTransaction {
            tab: 1,
            commit: true,
        })
        .await;
    assert!(matches!(
        resp,
        Response::TransactionEnded {
            result: Ok(()),
            in_transaction: Some(false),
            ..
        }
    ));
}

#[tokio::test]
async fn a_session_that_fails_to_open_leaves_no_transaction() {
    let (db, worker, cfg) = connected().await;
    *db.open_error.lock().unwrap() = Some(DbError::Query("Too many connections".into()));
    let resp = worker
        .run(execute(cfg.id, 1, "DELETE FROM t WHERE id = 1", true))
        .await;
    assert!(matches!(
        resp,
        Response::QueryDone {
            result: Err(_),
            lost_session: false,
            in_transaction: Some(false),
            ..
        }
    ));
}
