//! Saved queries: what gets to the store, and that there is always an answer.

use datadam_core::domain::{NotSavable, QueryChange, QueryChanged, QueryHome, SavedQuery};
use datadam_core::error::QueryError;
use datadam_core::ports::QueryStore;
use datadam_core::testing::MemoryQueries;

use super::*;
use crate::ChangeFailed;

fn worker(queries: &Arc<MemoryQueries>) -> Worker {
    Worker::new(Ports {
        queries: queries.clone(),
        ..ports()
    })
}

fn add(name: &str, driver: DriverKind, sql: &str) -> QueryChange {
    QueryChange::Add {
        name: name.into(),
        home: QueryHome {
            conn: 1,
            conn_name: "Shop".into(),
            driver,
            database: None,
        },
        sql: sql.into(),
        replace: None,
    }
}

async fn change(
    worker: &Worker,
    change: QueryChange,
    check: &[Dialect],
) -> Result<QueryChanged, ChangeFailed> {
    let request = Request::ChangeQuery {
        number: 7,
        change,
        check: check.to_vec(),
    };
    match worker.run(request).await {
        Response::QueryChanged { number: 7, result } => result,
        other => panic!("{other:?}"),
    }
}

async fn list(worker: &Worker) -> Result<Arc<Vec<SavedQuery>>, String> {
    match worker.run(Request::ListQueries { number: 8 }).await {
        Response::Queries { number: 8, result } => result,
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn a_query_is_saved_and_listed() {
    let store = Arc::new(MemoryQueries::default());
    let worker = worker(&store);
    *store.set_aside.lock().unwrap() = Some("/old.json".into());
    let changed = change(&worker, add("a", DriverKind::MySql, "SELECT 1"), &[]).await;
    let changed = changed.unwrap();
    assert_eq!(changed.set_aside.as_deref(), Some("/old.json"));
    assert_eq!(*list(&worker).await.unwrap(), [changed.query.unwrap()]);

    *store.error.lock().unwrap() = Some("The disk is full".into());
    assert_eq!(list(&worker).await, Err("The disk is full".into()));
    let failed = change(&worker, add("b", DriverKind::MySql, "SELECT 1"), &[]).await;
    assert_eq!(failed.unwrap_err().to_string(), "The disk is full");
}

#[tokio::test]
async fn sql_that_writes_never_gets_to_the_store() {
    let store = Arc::new(MemoryQueries::default());
    let worker = worker(&store);
    let next = "SELECT nextval('s')";
    let refused = Err(ChangeFailed::NotSavable(NotSavable::Writes {
        statement: next.into(),
    }));
    // In the dialect of the tab, and always in that of its own connection.
    let in_tab = change(
        &worker,
        add("a", DriverKind::MySql, next),
        &[Dialect::Postgres],
    );
    assert_eq!(in_tab.await, refused);
    let on_its_own = change(&worker, add("a", DriverKind::Postgres, next), &[]);
    assert_eq!(on_its_own.await, refused);
    assert!(store.changes.lock().unwrap().is_empty());
}

#[tokio::test]
async fn sql_is_checked_without_saving_it() {
    let worker = worker(&Arc::default());
    for (sql, dialect, good) in [
        ("SELECT 1", Dialect::MySql, true),
        ("DESCRIBE t", Dialect::MySql, true),
        ("DESCRIBE t", Dialect::Postgres, false),
    ] {
        let request = Request::CheckQuery {
            number: 9,
            sql: Arc::new(sql.into()),
            dialects: vec![dialect],
        };
        let answer = worker.run(request).await;
        let Response::QueryChecked { number: 9, result } = answer else {
            panic!("{answer:?}")
        };
        assert_eq!(result.is_ok(), good, "{sql}");
    }
}

/// A store that panics.
struct NoQueries;

impl QueryStore for NoQueries {
    fn list(&self) -> Result<Vec<SavedQuery>, String> {
        panic!("on purpose")
    }
    fn change(&self, _: QueryChange) -> Result<QueryChanged, QueryError> {
        panic!("on purpose")
    }
}

#[tokio::test]
async fn a_store_that_panics_gives_answers() {
    let worker = Worker::new(Ports {
        queries: Arc::new(NoQueries),
        ..ports()
    });
    for _ in 0..2 {
        assert_eq!(list(&worker).await, Err(PANICKED.into()));
        let changed = change(&worker, QueryChange::Delete { id: 1 }, &[]).await;
        assert_eq!(changed.unwrap_err().to_string(), PANICKED);
    }
}
