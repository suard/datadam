//! Exports of all rows.

use super::*;

#[tokio::test]
async fn a_session_that_panics_after_an_export_still_gives_an_answer() {
    for (probe, close) in [(true, false), (false, true), (true, true)] {
        let db = Arc::new(FakeDatabase::default());
        let exports = Arc::new(MemoryExports::default());
        let (bad, good): (Arc<dyn ExportFiles>, Arc<dyn ExportFiles>) =
            (Arc::new(Panicking), exports.clone());
        let worker = Worker::new(Ports {
            connector: Arc::new(FakeConnector::to(db.clone())),
            // Closing only comes up after a panic or a lost session.
            exports: if probe { good } else { bad },
            ..ports()
        });
        let cfg = ConnectionConfig::new(DriverKind::MariaDb);
        connect(&worker, &cfg).await;
        db.probe_panics.store(probe, Ordering::SeqCst);
        db.close_panics.store(close, Ordering::SeqCst);
        let Response::Exported {
            result,
            lost_session,
            in_transaction,
            ..
        } = worker.run(export_all_of(cfg.id)).await
        else {
            panic!("another answer");
        };
        // What was written is said, also when asking about the session fails.
        assert_eq!(result.is_ok(), probe, "{probe} {close}");
        assert!(lost_session);
        assert_eq!(in_transaction, Some(false));
    }
}

/// Export files that panic, as a bug would.
struct Panicking;

impl ExportFiles for Panicking {
    fn create(
        &self,
        _: &Path,
    ) -> Result<Box<dyn datadam_core::ports::ExportFile>, datadam_core::error::ExportError> {
        panic!("on purpose")
    }
}

/// The app counts the exports that are out, and quitting waits for them.
#[tokio::test]
async fn an_export_of_all_rows_that_panics_gives_an_answer() {
    let db = Arc::new(FakeDatabase::default());
    let worker = Worker::new(Ports {
        connector: Arc::new(FakeConnector::to(db.clone())),
        exports: Arc::new(Panicking),
        ..ports()
    });
    let cfg = ConnectionConfig::new(DriverKind::MariaDb);
    connect(&worker, &cfg).await;
    let Response::Exported {
        result,
        lost_session,
        in_transaction,
        ..
    } = worker.run(export_all_of(cfg.id)).await
    else {
        panic!("another answer");
    };
    let wrong = DbError::Other("Something went wrong in Datadam".into());
    assert_eq!(result.unwrap_err(), wrong);
    // The session may be halfway through reading, so it is closed.
    assert!(lost_session);
    assert_eq!(in_transaction, Some(false));
    assert_eq!(executed(&db).last().unwrap(), "CLOSE");
}

#[tokio::test]
async fn an_export_goes_where_the_ports_say() {
    let db = Arc::new(FakeDatabase::default());
    let exports = Arc::new(MemoryExports::default());
    let worker = Worker::new(Ports {
        connector: Arc::new(FakeConnector::to(db)),
        exports: exports.clone(),
        ..ports()
    });
    let cfg = ConnectionConfig::new(DriverKind::MariaDb);
    connect(&worker, &cfg).await;
    let path = std::path::PathBuf::from("t.json");
    let job = json("t.json");
    let request = all_rows(cfg.id, job, false);
    let Response::Exported { result, .. } = worker.run(request).await else {
        panic!("another answer");
    };
    assert_eq!(result.unwrap().path.as_ref(), Some(&path));
    assert!(!has_session(&worker, 1));
    assert_eq!(exports.saved.lock().unwrap()[&path], "[]\n");
}

/// With the tab still there, as after a Disconnect, and for a table too.
#[tokio::test]
async fn a_stopped_export_ends_at_once_and_closes_its_session() {
    for keep_session in [true, false] {
        let db = Arc::new(FakeDatabase::default());
        db.reading_hangs.store(true, Ordering::SeqCst);
        let exports = Arc::new(MemoryExports::default());
        let worker = Worker::new(Ports {
            connector: Arc::new(FakeConnector::to(db.clone())),
            exports: exports.clone(),
            ..ports()
        });
        let cfg = ConnectionConfig::new(DriverKind::MariaDb);
        connect(&worker, &cfg).await;
        let job = json("t.json");
        let stop = job.stop.clone();
        let export = tokio::spawn(worker.run(all_rows(cfg.id, job, keep_session)));
        while !executed(&db).iter().any(|sql| sql.starts_with("again")) {
            tokio::task::yield_now().await;
        }
        assert!(stop.stop());
        let answer = tokio::time::timeout(Duration::from_secs(1), export).await;
        let (error, lost) = outcome(answer.expect("at once").unwrap());
        assert_eq!(error, Some(DbError::Other(STOPPED.into())));
        assert!(!lost, "nobody has to hear that a session was lost");
        assert_eq!(executed(&db).last().unwrap(), "CLOSE");
        assert!(!has_session(&worker, 1));
        assert!(exports.saved.lock().unwrap().is_empty());
    }
}

/// The tab was closed while it was on its way here.
#[tokio::test]
async fn an_export_that_was_stopped_already_does_not_begin() {
    let (db, worker, cfg) = connected().await;
    let mut job = json("t.json");
    job.path = None;
    job.stop.stop();
    let (error, _) = outcome(worker.run(all_rows(cfg.id, job, true)).await);
    assert_eq!(error, Some(DbError::Other(STOPPED.into())));
    assert!(!has_session(&worker, 1));
    assert!(executed(&db).is_empty(), "it did not even begin");
}
