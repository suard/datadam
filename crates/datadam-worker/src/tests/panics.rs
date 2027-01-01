//! Every question gets an answer, also when its work panics.

use super::*;

#[tokio::test]
async fn a_session_that_panics_on_close_still_answers_the_disconnect() {
    let db = Arc::new(FakeDatabase::default());
    let worker = Worker::new(Ports {
        connector: Arc::new(FakeConnector::to(db.clone())),
        exports: Arc::new(MemoryExports::default()),
        ..ports()
    });
    let cfg = ConnectionConfig::new(DriverKind::MariaDb);
    connect(&worker, &cfg).await;
    // Leaves a session open on the tab.
    worker.run(export_all_of(cfg.id)).await;
    db.close_panics.store(true, Ordering::SeqCst);
    let answer = worker.run(disconnect(cfg.id)).await;
    assert!(matches!(answer, Response::Disconnected(_)));
}

/// A keychain that panics.
struct NoKeychain;

impl SecretStore for NoKeychain {
    fn get(&self, _: ConnId) -> Result<Option<String>, SecretError> {
        panic!("on purpose")
    }
    fn set(&self, _: ConnId, _: &str) -> Result<(), SecretError> {
        panic!("on purpose")
    }
    fn delete(&self, _: ConnId) -> Result<(), SecretError> {
        panic!("on purpose")
    }
}

/// A file with licenses that panics when it is opened.
struct BadLicenses;

impl LicenseFile for BadLicenses {
    fn is_there(&self) -> bool {
        true
    }
    fn open(&self) -> Result<(), OpenError> {
        panic!("on purpose")
    }
}

#[tokio::test]
async fn licenses_that_panic_give_an_answer() {
    let worker = Worker::new(Ports {
        licenses: Arc::new(BadLicenses),
        ..ports()
    });
    let answer = worker.run(Request::OpenLicenses).await;
    assert!(matches!(answer, Response::LicensesOpened(Err(e)) if e.0.contains(WRONG)));
}

/// What asks for something waits for the answer, for good if none comes.
#[tokio::test]
async fn a_keychain_that_panics_gives_an_answer() {
    let worker = Worker::new(Ports {
        secrets: Arc::new(NoKeychain),
        ..ports()
    });
    let cfg = ConnectionConfig::new(DriverKind::MariaDb);
    let answer = worker.run(connect_with(&cfg, true, 1)).await;
    assert!(
        matches!(&answer, Response::NeedPassword(_, why) if why.to_string().contains(WRONG)),
        "{answer:?}"
    );
    let answer = worker
        .run(Request::TestConnection {
            cfg,
            from_keychain: true,
        })
        .await;
    assert!(matches!(answer, Response::TestResult(Err(e)) if e.contains(WRONG)));
    let answer = worker.run(Request::SavePassword(1, Some("x".into()))).await;
    assert!(matches!(answer, Response::PasswordSaved(1, Err(e)) if e.contains(WRONG)));
    let answer = worker.run(Request::SavePassword(1, None)).await;
    assert!(matches!(answer, Response::PasswordRemoved(1, Err(e)) if e.contains(WRONG)));
}

#[tokio::test]
async fn a_connect_that_panics_gives_an_answer() {
    let db = Arc::new(FakeDatabase::default());
    let (worker, connector, _) = worker(&db);
    connector.panics.store(true, Ordering::SeqCst);
    let cfg = ConnectionConfig::new(DriverKind::MariaDb);
    let answer = worker.run(connect_with(&cfg, false, next_attempt())).await;
    assert!(matches!(answer, Response::Connected(_, Err(e)) if e == WRONG));
    let answer = worker
        .run(Request::TestConnection {
            cfg,
            from_keychain: false,
        })
        .await;
    assert!(matches!(answer, Response::TestResult(Err(e)) if e == WRONG));
}

/// Its session may be halfway through something, so it is closed.
#[tokio::test]
async fn a_run_that_panics_gives_an_answer_and_loses_its_session() {
    for (in_run, probe) in [(true, false), (false, true), (true, true)] {
        let (db, worker, cfg) = connected().await;
        worker.run(execute(cfg.id, 1, "BEGIN", false)).await;
        db.panics.store(in_run, Ordering::SeqCst);
        db.probe_panics.store(probe, Ordering::SeqCst);
        let Response::QueryDone {
            result,
            lost_session,
            in_transaction,
            session_database,
            ..
        } = worker.run(execute(cfg.id, 1, "SELECT 1", false)).await
        else {
            panic!("another answer");
        };
        assert_eq!(result.is_err(), in_run, "{probe}");
        if let Err(failure) = result {
            assert_eq!(failure.said.message, WRONG);
            assert!(failure.no_answer, "it can have been done");
        }
        assert!(lost_session, "{in_run} {probe}");
        assert_eq!(in_transaction, Some(false));
        assert_eq!(session_database, Some(SessionDatabase::FromSettings));
        assert_eq!(executed(&db).last().unwrap(), "CLOSE");
        // The next run gets a new one.
        db.panics.store(false, Ordering::SeqCst);
        db.probe_panics.store(false, Ordering::SeqCst);
        let next = worker.run(execute(cfg.id, 1, "SELECT 2", false)).await;
        assert!(matches!(next, Response::QueryDone { result: Ok(_), .. }));
    }
}

#[tokio::test]
async fn the_end_of_a_transaction_that_panics_gives_an_answer() {
    let (db, worker, cfg) = connected().await;
    worker.run(execute(cfg.id, 1, "BEGIN", false)).await;
    db.panics.store(true, Ordering::SeqCst);
    let end = Request::EndTransaction {
        tab: 1,
        commit: true,
    };
    let Response::TransactionEnded {
        result,
        in_transaction,
        lost_session,
        ..
    } = worker.run(end).await
    else {
        panic!("another answer");
    };
    assert_eq!(result, Err(EditError::Unknown(WRONG.into())));
    assert_eq!((in_transaction, lost_session), (Some(false), true));
    db.close_panics.store(true, Ordering::SeqCst);
    db.panics.store(false, Ordering::SeqCst);
    worker.run(execute(cfg.id, 2, "SELECT 1", false)).await;
    let answer = worker.run(Request::CloseSession(2)).await;
    assert!(matches!(answer, Response::SessionClosed(2)));
}

/// Only a commit can have been done before the connection broke.
#[tokio::test]
async fn a_commit_without_an_answer_is_not_said_to_have_failed() {
    let gone = || DbError::Unreachable("broken pipe".into());
    let deadlock = || DbError::Other("deadlock".into());
    for (commit, error, unknown) in [
        (true, gone(), true),
        (true, deadlock(), false),
        (false, gone(), false),
    ] {
        let (db, worker, cfg) = connected().await;
        worker.run(execute(cfg.id, 1, "BEGIN", false)).await;
        let said = error.to_string();
        *db.session_error.lock().unwrap() = Some(error);
        let end = Request::EndTransaction { tab: 1, commit };
        let Response::TransactionEnded { result, .. } = worker.run(end).await else {
            panic!("another answer");
        };
        let expected = if unknown {
            EditError::Unknown(said)
        } else {
            EditError::Failed(said)
        };
        assert_eq!(result, Err(expected));
    }
}

/// Everything else that a window waits for.
#[tokio::test]
async fn a_question_that_panics_gives_an_answer() {
    let (db, worker, cfg) = connected().await;
    db.panics.store(true, Ordering::SeqCst);
    let conn = cfg.id;
    let (tab, number, round) = (1, 1, 1);
    let names = || ("shop".to_string(), "orders".to_string());
    let key = RowKey(vec![("id".into(), "1".into())]);

    let select = select_table(conn, "", ConnectionMode::Normal);
    let answer = worker.run(select).await;
    assert!(
        matches!(&answer, Response::QueryDone { result: Err(e), .. } if e.said.message == WRONG),
        "{answer:?}"
    );

    let (database, table) = names();
    let fetch = Request::FetchRow {
        conn,
        number,
        database,
        table,
        key: key.clone(),
    };
    let answer = worker.run(fetch).await;
    assert!(matches!(answer, Response::RowFetched { result: Err(e), .. } if e == WRONG));

    let answer = worker.run(Request::ListDatabases(conn)).await;
    assert!(matches!(answer, Response::Databases(_, Err(e)) if e == WRONG));
    let (database, table) = names();
    let list = Request::ListTables { conn, database };
    let answer = worker.run(list).await;
    assert!(matches!(answer, Response::Tables(_, _, Err(e)) if e == WRONG));
    let database = names().0;
    let structure = Request::LoadStructure {
        conn,
        tab,
        database,
        table,
    };
    let answer = worker.run(structure).await;
    assert!(matches!(answer, Response::Structure(_, Err(e)) if e == WRONG));
    let (database, table) = names();
    let props = Request::TableProps {
        conn,
        tab,
        database,
        table,
    };
    let answer = worker.run(props).await;
    assert!(matches!(answer, Response::TableProps(_, Err(e)) if e == WRONG));
    let (database, table) = names();
    let count = Request::CountRows {
        conn,
        tab,
        database,
        table,
    };
    let answer = worker.run(count).await;
    assert!(matches!(answer, Response::RowCount(_, Err(e)) if e == WRONG));
    let database = names().0;
    let keys = Request::ForeignKeys {
        conn,
        round,
        database,
    };
    let answer = worker.run(keys).await;
    assert!(matches!(answer, Response::ForeignKeys { result: Err(e), .. } if e == WRONG));
    let database = names().0;
    let schema = Request::LoadSchema {
        conn,
        round,
        database,
    };
    let answer = worker.run(schema).await;
    assert!(matches!(answer, Response::SchemaLoaded { result: Err(e), .. } if e == WRONG));
    let (database, table) = names();
    let referenced = Request::FetchReferenced {
        conn,
        peek: 1,
        database,
        table,
        key,
    };
    let answer = worker.run(referenced).await;
    assert!(matches!(answer, Response::Referenced(_, Err(e)) if e == WRONG));
    let (database, table) = names();
    let mut graph = RowGraph::open(database, table, Vec::new(), Vec::new());
    let lookup = Request::RowLookup {
        conn,
        tab,
        round,
        lookup: graph.next_lookups().remove(0),
    };
    let answer = worker.run(lookup).await;
    assert!(
        matches!(
            &answer,
            Response::RowLookup {
                answer: Answer::Relations(Err(LookupError::Failed(e))),
                ..
            } if e == WRONG
        ),
        "{answer:?}"
    );
}
