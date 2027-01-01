//! Asking again, asking for more, and refused runs.

use super::*;

#[tokio::test]
async fn a_query_runs_again_as_a_second_time_and_not_in_a_transaction() {
    let (db, worker, cfg) = connected().await;
    worker.run(execute(cfg.id, 1, "SELECT 1", false)).await;
    for request in again(cfg.id, Some("closed")) {
        assert_eq!(outcome(worker.run(request).await), (None, false));
    }
    let ran = ["SELECT 1", "again: SELECT 1", "again: SELECT 1"];
    assert_eq!(*db.executed.lock().unwrap(), ran);

    // The app does not know of it, but the server does.
    *db.in_transaction.lock().unwrap() = true;
    for request in again(cfg.id, Some("closed")) {
        let (error, _) = outcome(worker.run(request).await);
        assert_eq!(error, Some(DbError::Other(IN_TRANSACTION.into())));
    }
    assert_eq!(*db.executed.lock().unwrap(), ran);
}

#[tokio::test]
async fn a_query_does_not_run_again_on_another_session() {
    let gone = || Some(DbError::Unreachable("broken pipe".into()));
    for i in 0..2 {
        for lost_while_running in [false, true] {
            let db = Arc::new(FakeDatabase::default());
            let (worker, _, _) = worker(&db);
            let cfg = ConnectionConfig::new(DriverKind::Postgres);
            connect(&worker, &cfg).await;
            worker.run(execute(cfg.id, 1, "SELECT 1", false)).await;
            if lost_while_running {
                *db.session_error.lock().unwrap() = gone();
            } else {
                *db.probe_error.lock().unwrap() = gone();
            }
            // The second time there is no session at all.
            for lost in [lost_while_running, false] {
                let request = again(cfg.id, Some("closed")).into_iter().nth(i).unwrap();
                let (error, lost_session) = outcome(worker.run(request).await);
                let closed = OnlyOnce::SessionClosed("closed".into());
                assert_eq!(error, Some(DbError::OnlyOnce(closed)));
                assert_eq!(lost_session, lost);
            }
            assert_eq!(*db.sessions.lock().unwrap(), 1);
            let ran = db.executed.lock().unwrap();
            assert!(!ran.iter().any(|sql| sql.starts_with("again")), "{ran:?}");
        }
    }
}

#[tokio::test]
async fn asking_for_more_says_whether_the_rows_go_on() {
    let rows = |values: &[&str]| -> Rows {
        let row = |v: &&str| vec![Cell::Text((*v).into())];
        values.iter().map(row).collect::<Vec<_>>().into()
    };
    let mut db = FakeDatabase::default();
    db.result.rows = rows(&["1", "2", "3"]);
    let (worker, _, _) = worker(&Arc::new(db));
    let cfg = ConnectionConfig::new(DriverKind::MariaDb);
    connect(&worker, &cfg).await;
    for (old, expect) in [
        (None, true),
        (Some(rows(&["1", "2"])), true),
        (Some(rows(&["2", "1"])), false),
    ] {
        let mut request = execute(cfg.id, 1, "SELECT 1", false);
        if let Request::Execute { after, .. } = &mut request {
            *after = old;
        }
        let Response::QueryDone { result, .. } = worker.run(request).await else {
            panic!("another answer");
        };
        assert_eq!(result.unwrap().goes_on, expect);
    }
}

#[tokio::test]
async fn a_refused_run_comes_back_explained() {
    let (db, worker, cfg) = connected().await;
    let message = "You have an error in your SQL syntax near 'FORM t' at line 1";
    *db.session_error.lock().unwrap() = Some(DbError::Query(ServerError {
        code: Some("1064".into()),
        ..message.into()
    }));
    let resp = worker
        .run(execute(cfg.id, 1, "SELECT * FORM t", false))
        .await;
    let Response::QueryDone {
        sql,
        result: Err(failure),
        ..
    } = resp
    else {
        panic!("another answer");
    };
    // The text is shared, not copied.
    assert!(Arc::ptr_eq(&failure.sql, &sql));
    assert_eq!(failure.explained.title, "Syntax error");
    let marked = failure.lines.iter().flatten().filter(|p| p.marked);
    let marked: Vec<&str> = marked.map(|p| p.text.as_str()).collect();
    assert_eq!(marked, ["FORM"]);
}

/// Explaining an error takes a while for a long script, and the user can
/// disconnect meanwhile.
#[tokio::test]
async fn a_disconnect_during_the_explaining_leaves_no_session_to_tell_of() {
    for reconnect in [false, true] {
        let (db, worker, cfg) = connected().await;
        worker.run(execute(cfg.id, 1, "BEGIN", false)).await;
        *db.session_error.lock().unwrap() = Some(DbError::Query("no".into()));
        let long = "SELECT 1; ".repeat(100_000);
        let mut run = std::pin::pin!(worker.run(execute(cfg.id, 1, &long, false)));
        let first = std::future::poll_fn(|cx| Poll::Ready(run.as_mut().poll(cx))).await;
        assert!(first.is_pending(), "it explains");
        worker.run(disconnect(cfg.id)).await;
        if reconnect {
            connect(&worker, &cfg).await;
        }
        let Response::QueryDone {
            result: Err(_),
            in_transaction,
            session_database,
            ..
        } = run.await
        else {
            panic!("another answer");
        };
        assert_eq!(in_transaction, Some(false), "{reconnect}");
        assert_eq!(session_database, Some(SessionDatabase::FromSettings));
    }
}
