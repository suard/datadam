//! Changed rows whose answer does not come.

use super::*;

fn edit(conn: ConnId) -> Request {
    Request::ApplyEdit {
        conn,
        tab: 1,
        number: 7,
        edit: RowEdit::Insert {
            database: "shop".into(),
            table: "orders".into(),
            values: Vec::new(),
        },
    }
}

fn edited(answer: Response) -> Result<u64, EditError> {
    match answer {
        Response::EditDone {
            number: 7, result, ..
        } => result,
        other => panic!("another answer: {other:?}"),
    }
}

/// The dialog waits for the answer, so there has to be one. And it may only say
/// that nothing was changed when that is so.
#[tokio::test]
async fn a_change_that_ends_halfway_is_not_said_to_have_failed() {
    let db = Arc::new(FakeDatabase::default());
    let (worker, _, _) = worker(&db);
    let cfg = ConnectionConfig::new(DriverKind::MariaDb);
    let result = edited(worker.run(edit(cfg.id)).await);
    assert_eq!(result, Err(EditError::Failed("Not connected".into())));

    connect(&worker, &cfg).await;
    *db.edit_error.lock().unwrap() = Some(DbError::Other("duplicate id".into()));
    let result = edited(worker.run(edit(cfg.id)).await);
    assert_eq!(result, Err(EditError::Failed("duplicate id".into())));

    *db.edit_error.lock().unwrap() = Some(DbError::Unreachable("broken pipe".into()));
    let result = edited(worker.run(edit(cfg.id)).await);
    assert!(matches!(result, Err(EditError::Unknown(_))), "{result:?}");

    db.edit_panics.store(true, Ordering::SeqCst);
    let result = edited(worker.run(edit(cfg.id)).await);
    let wrong = "Something went wrong in Datadam";
    assert_eq!(result, Err(EditError::Unknown(wrong.into())));
}

/// Starts a change that the server does not answer yet, and disconnects.
async fn edit_while_disconnecting(
    db: &Arc<FakeDatabase>,
) -> (tokio::task::JoinHandle<Response>, Instant) {
    let (worker, _, _) = worker(db);
    let cfg = ConnectionConfig::new(DriverKind::MariaDb);
    connect(&worker, &cfg).await;
    db.edit_waits.store(true, Ordering::SeqCst);
    let change = tokio::spawn(worker.run(edit(cfg.id)));
    while db.edits.load(Ordering::SeqCst) == 0 {
        tokio::task::yield_now().await;
    }
    let start = Instant::now();
    worker.run(disconnect(cfg.id)).await;
    (change, start)
}

#[tokio::test]
async fn a_change_without_an_answer_ends_with_its_connection() {
    let db = Arc::new(FakeDatabase::default());
    let (change, start) = edit_while_disconnecting(&db).await;
    let answer = tokio::time::timeout(CLOSE_TIMEOUT * 2, change).await;
    db.edit_waits.store(false, Ordering::SeqCst);
    let result = edited(answer.expect("an answer").unwrap());
    assert!(matches!(result, Err(EditError::Unknown(_))), "{result:?}");
    // Closing lets the server finish what it can.
    let took = start.elapsed();
    assert!(took >= CLOSE_TIMEOUT, "{took:?}");
}

#[tokio::test]
async fn a_change_that_is_done_while_the_connection_closes_is_done() {
    let db = Arc::new(FakeDatabase::default());
    let (change, _) = edit_while_disconnecting(&db).await;
    db.edit_waits.store(false, Ordering::SeqCst);
    assert_eq!(edited(change.await.unwrap()), Ok(1));
}
