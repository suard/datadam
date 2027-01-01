//! The session of a tab: which server it is on, and when it ends.

use super::*;

/// A worker on two servers. The first one is slow with something once a test
/// holds that: see [`hold`].
async fn on_two_servers() -> (
    Worker,
    ConnectionConfig,
    Arc<FakeDatabase>,
    Arc<FakeDatabase>,
) {
    let [first, second] = [(); 2].map(|()| Arc::new(FakeDatabase::default()));
    let hosts = [
        ("first".into(), first.clone()),
        ("second".into(), second.clone()),
    ];
    let worker = Worker::new(Ports {
        connector: Arc::new(FakeConnector::to_hosts(hosts.into())),
        exports: Arc::new(MemoryExports::default()),
        ..ports()
    });
    let mut cfg = ConnectionConfig::new(DriverKind::MariaDb);
    cfg.host = "first".into();
    connect(&worker, &cfg).await;
    (worker, cfg, first, second)
}

async fn move_to_second(worker: &Worker, cfg: &mut ConnectionConfig) {
    worker.run(disconnect(cfg.id)).await;
    cfg.host = "second".into();
    connect(worker, cfg).await;
}

/// Holds up the next one of `place`, until the test ends it.
fn hold(place: &Mutex<Option<Arc<Held>>>) -> Arc<Held> {
    let held = Arc::new(Held::default());
    *place.lock().unwrap() = Some(held.clone());
    held
}

async fn reached(place: &Mutex<Option<Arc<Held>>>) {
    while place.lock().unwrap().is_some() {
        tokio::task::yield_now().await;
    }
}

/// The transaction there is not the one of the older run.
#[tokio::test]
async fn a_run_that_ends_late_leaves_the_newer_session_alone() {
    for how in ["run", "export", "stopped", "commit"] {
        let (worker, mut cfg, first, second) = on_two_servers().await;
        let job = json("t.json");
        let stop = job.stop.clone();
        if how == "commit" {
            worker.run(execute(cfg.id, 1, "UPDATE a", true)).await;
        }
        let older = match how {
            "run" => execute(cfg.id, 1, "SELECT 1", false),
            "commit" => Request::EndTransaction {
                tab: 1,
                commit: true,
            },
            _ => all_rows(cfg.id, job, false),
        };
        let held = hold(&first.held);
        let older = tokio::spawn(worker.run(older));
        reached(&first.held).await;
        move_to_second(&worker, &mut cfg).await;
        worker.run(execute(cfg.id, 1, "UPDATE b", true)).await;

        if how == "stopped" {
            stop.stop();
        } else {
            held.end(broken());
        }
        let (lost, open) = match older.await.unwrap() {
            Response::QueryDone {
                lost_session,
                in_transaction,
                ..
            }
            | Response::Exported {
                lost_session,
                in_transaction,
                ..
            }
            | Response::TransactionEnded {
                lost_session,
                in_transaction,
                ..
            } => (lost_session, in_transaction),
            other => panic!("another answer: {other:?}"),
        };
        // Its own session was closed by then.
        assert_eq!((lost, open), (false, Some(false)), "{how}");
        let did = executed(&second);
        assert_eq!(did, ["START TRANSACTION", "UPDATE b"], "{how}");
    }
}

/// The question about it is still on its way.
#[tokio::test]
async fn a_session_that_is_checked_when_its_export_stops_is_closed() {
    let (worker, cfg, first, _) = on_two_servers().await;
    worker.run(execute(cfg.id, 1, "SELECT 1", false)).await;
    assert!(has_session(&worker, 1));
    let _held = hold(&first.probe_held);
    let job = json("t.json");
    let stop = job.stop.clone();
    let export = tokio::spawn(worker.run(all_rows(cfg.id, job, true)));
    reached(&first.probe_held).await;
    stop.stop();
    export.await.unwrap();
    assert!(!has_session(&worker, 1));
}

/// It waits for its session on the first server when the user goes on to
/// the second one.
#[tokio::test]
async fn a_run_never_goes_on_to_another_server() {
    let (worker, mut cfg, first, second) = on_two_servers().await;
    worker.run(execute(cfg.id, 1, "SELECT 1", false)).await;
    let held = hold(&first.probe_held);
    let older = tokio::spawn(worker.run(execute(cfg.id, 1, "DELETE FROM a", false)));
    reached(&first.probe_held).await;
    move_to_second(&worker, &mut cfg).await;
    held.end(broken());
    let Response::QueryDone { result, .. } = older.await.unwrap() else {
        panic!("another answer");
    };
    assert!(result.is_err());
    assert_eq!(executed(&second).len(), 0);
    let did = executed(&first).join(", ");
    assert!(!did.contains("DELETE"), "{did}");
}

/// Whatever the app thinks: no Disconnect came before the second Connect.
#[tokio::test]
async fn a_connect_closes_the_sessions_of_the_connection_it_replaces() {
    let (worker, mut cfg, first, second) = on_two_servers().await;
    worker.run(execute(cfg.id, 1, "UPDATE a", true)).await;
    let mut other = ConnectionConfig::new(DriverKind::MariaDb);
    other.id = cfg.id + 1;
    other.host = "first".into();
    connect(&worker, &other).await;
    worker.run(execute(other.id, 2, "UPDATE c", true)).await;
    first.close_hangs.store(true, Ordering::SeqCst);
    cfg.host = "second".into();
    let start = Instant::now();
    connect(&worker, &cfg).await;
    assert!(
        start.elapsed() < CLOSE_TIMEOUT,
        "it waits for the older one"
    );
    assert!(!has_session(&worker, 1));
    assert!(has_session(&worker, 2), "only those of the same connection");
    worker.run(execute(cfg.id, 1, "UPDATE b", false)).await;
    assert_eq!(executed(&second), ["UPDATE b"]);
    let did = executed(&first);
    assert!(!did.contains(&"UPDATE b".to_string()), "{did:?}");
}

#[tokio::test]
async fn a_tab_keeps_its_session_between_runs() {
    let (db, worker, cfg) = connected().await;
    worker.run(execute(cfg.id, 1, "SELECT 1", false)).await;
    worker.run(execute(cfg.id, 1, "SELECT 2", false)).await;
    assert_eq!(*db.sessions.lock().unwrap(), 1);
    worker.run(execute(cfg.id, 2, "SELECT 3", false)).await;
    assert_eq!(*db.sessions.lock().unwrap(), 2);
    assert_eq!(executed(&db), ["SELECT 1", "SELECT 2", "SELECT 3"]);
}

#[tokio::test]
async fn closing_a_session_rolls_back_and_frees_it() {
    let (db, worker, cfg) = connected().await;
    worker.run(execute(cfg.id, 1, "SELECT 1", false)).await;
    worker.run(Request::CloseSession(1)).await;
    assert_eq!(executed(&db).last().unwrap(), "CLOSE");
    // A closed tab never runs again: a late run opens nothing.
    let resp = worker.run(execute(cfg.id, 1, "SELECT 2", false)).await;
    assert!(matches!(resp, Response::QueryDone { result: Err(_), .. }));
    assert_eq!(*db.sessions.lock().unwrap(), 1);
}

#[tokio::test]
async fn a_run_for_a_tab_closed_before_it_ran_opens_no_session() {
    let (db, worker, cfg) = connected().await;
    worker.run(Request::CloseSession(5)).await;
    let resp = worker
        .run(execute(cfg.id, 5, "UPDATE t SET a = 1 WHERE id = 1", true))
        .await;
    assert!(matches!(
        resp,
        Response::QueryDone {
            result: Err(_),
            in_transaction: Some(false),
            ..
        }
    ));
    assert_eq!(*db.sessions.lock().unwrap(), 0);
    assert!(executed(&db).is_empty());
}

#[tokio::test]
async fn an_idle_session_that_went_stale_is_reopened_quietly() {
    let (db, worker, cfg) = connected().await;
    worker.run(execute(cfg.id, 1, "SELECT 1", false)).await;
    // The server dropped the idle connection (wait_timeout).
    *db.probe_error.lock().unwrap() = Some(DbError::Unreachable("gone".into()));
    let resp = worker.run(execute(cfg.id, 1, "SELECT 2", false)).await;
    assert!(
        matches!(
            resp,
            Response::QueryDone {
                result: Ok(_),
                lost_session: false,
                ..
            }
        ),
        "{resp:?}"
    );
    assert_eq!(*db.sessions.lock().unwrap(), 2);
}

#[tokio::test]
async fn disconnecting_closes_the_sessions_of_that_connection() {
    let (db, worker, cfg) = connected().await;
    worker.run(execute(cfg.id, 1, "SELECT 1", false)).await;
    worker.run(disconnect(cfg.id)).await;
    assert_eq!(executed(&db).last().unwrap(), "CLOSE");
}

#[tokio::test]
async fn a_lost_session_is_reported_and_replaced() {
    let (db, worker, cfg) = connected().await;
    worker.run(execute(cfg.id, 1, "SELECT 1", false)).await;
    *db.session_error.lock().unwrap() = Some(DbError::Unreachable("gone".into()));
    let resp = worker.run(execute(cfg.id, 1, "SELECT 2", false)).await;
    assert!(matches!(
        resp,
        Response::QueryDone {
            result: Err(_),
            lost_session: true,
            ..
        }
    ));
    worker.run(execute(cfg.id, 1, "SELECT 3", false)).await;
    assert_eq!(*db.sessions.lock().unwrap(), 2);
}

/// Asks something on the session of tab 1 that ends only after the tab has a
/// session on a new connection, with a transaction. Gives the late answer, and
/// what the new server ran, one more change included.
async fn outlived(ask: impl FnOnce(ConnId) -> Request, end: HeldEnd) -> (Response, Vec<String>) {
    let [old, new] = [(); 2].map(|()| Arc::new(FakeDatabase::default()));
    let (worker, connector, _) = worker(&old);
    let cfg = ConnectionConfig::new(DriverKind::MariaDb);
    connect(&worker, &cfg).await;
    worker.run(execute(cfg.id, 1, "SELECT 1", false)).await;
    let held = Arc::new(Held::default());
    *old.held.lock().unwrap() = Some(held.clone());
    let late = tokio::spawn(worker.run(ask(cfg.id)));
    while old.held.lock().unwrap().is_some() {
        tokio::task::yield_now().await;
    }
    worker.run(disconnect(cfg.id)).await;
    connector.switch(Some(new.clone()));
    connect(&worker, &cfg).await;
    let insert = |sql, begin| worker.run(execute(cfg.id, 1, sql, begin));
    insert("INSERT INTO t VALUES ('a')", true).await;
    held.end(end);
    let late = late.await.unwrap();
    insert("INSERT INTO t VALUES ('b')", false).await;
    assert_eq!(*new.sessions.lock().unwrap(), 1, "{late:?}");
    let ran = executed(&new);
    (late, ran)
}

/// Whatever it was, and however it ends: the session of the tab is another one
/// by now, and so is the transaction.
#[tokio::test]
async fn what_ends_late_leaves_the_new_session_of_the_tab_alone() {
    for end in [
        HeldEnd::Fails(DbError::Unreachable("broken pipe".into())),
        HeldEnd::Panics,
        HeldEnd::Runs,
    ] {
        let asks: [fn(ConnId) -> Request; 5] = [
            |conn| execute(conn, 1, "SELECT 2", false),
            |conn| again(conn, None).into_iter().next().unwrap(),
            |conn| again(conn, None).into_iter().nth(1).unwrap(),
            |_| Request::EndTransaction {
                tab: 1,
                commit: true,
            },
            |_| Request::EndTransaction {
                tab: 1,
                commit: false,
            },
        ];
        for (i, ask) in asks.into_iter().enumerate() {
            let (late, ran) = outlived(ask, end.clone()).await;
            let expected = [
                "START TRANSACTION",
                "INSERT INTO t VALUES ('a')",
                "INSERT INTO t VALUES ('b')",
            ];
            assert_eq!(ran, expected, "{i}, {end:?}");
            let (Response::QueryDone {
                lost_session,
                in_transaction,
                ..
            }
            | Response::Exported {
                lost_session,
                in_transaction,
                ..
            }
            | Response::TransactionEnded {
                lost_session,
                in_transaction,
                ..
            }) = &late
            else {
                panic!("another answer: {late:?}");
            };
            // Its own session was closed by then.
            assert_eq!(
                (*lost_session, *in_transaction),
                (false, Some(false)),
                "{i}, {end:?}"
            );
            if let Response::QueryDone {
                session_database, ..
            } = &late
            {
                assert_eq!(*session_database, None, "{i}, {end:?}");
            }
        }
    }
}

/// The connection ends while a run still asks whether its session is there. It
/// does not go on with the next connection.
#[tokio::test]
async fn a_run_does_not_begin_on_a_later_connection() {
    for end in [
        HeldEnd::Runs,
        HeldEnd::Fails(DbError::Unreachable("broken pipe".into())),
    ] {
        for has_session in [true, false] {
            let [old, new] = [(); 2].map(|()| Arc::new(FakeDatabase::default()));
            let (worker, connector, _) = worker(&old);
            let cfg = ConnectionConfig::new(DriverKind::MariaDb);
            connect(&worker, &cfg).await;
            worker.run(execute(cfg.id, 1, "SELECT 1", false)).await;
            let held = Arc::new(Held::default());
            *old.probe_held.lock().unwrap() = Some(held.clone());
            let late = execute(cfg.id, 1, "DELETE FROM t WHERE id = 1", false);
            let late = tokio::spawn(worker.run(late));
            while old.probe_held.lock().unwrap().is_some() {
                tokio::task::yield_now().await;
            }
            worker.run(disconnect(cfg.id)).await;
            connector.switch(Some(new.clone()));
            connect(&worker, &cfg).await;
            if has_session {
                worker.run(execute(cfg.id, 1, "SELECT 2", true)).await;
            }
            held.end(end.clone());
            let (error, lost) = outcome(late.await.unwrap());
            let what = format!("{end:?}, {has_session}");
            assert!(error.is_some() && !lost, "{what}");
            let ran_on_old = executed(&old).into_iter().filter(|sql| sql != "CLOSE");
            assert_eq!(ran_on_old.collect::<Vec<_>>(), ["SELECT 1"], "{what}");
            let expected: &[&str] = match has_session {
                true => &["START TRANSACTION", "SELECT 2"],
                false => &[],
            };
            assert_eq!(executed(&new), expected, "{what}");
        }
    }
}
