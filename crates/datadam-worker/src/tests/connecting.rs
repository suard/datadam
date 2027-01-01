//! Passwords, and connects and disconnects that cross each other.

use super::*;

#[tokio::test]
async fn connect_takes_the_password_from_the_keychain() {
    let db = Arc::new(FakeDatabase::default());
    let (worker, connector, secrets) = worker(&db);
    let cfg = ConnectionConfig::new(DriverKind::MariaDb);
    secrets.set(cfg.id, "from keychain").unwrap();
    worker.run(connect_with(&cfg, true, 1)).await;
    assert_eq!(
        connector.connects.lock().unwrap()[0].password,
        "from keychain"
    );
}

#[tokio::test]
async fn disconnecting_from_a_dead_server_takes_one_time_limit() {
    let (db, worker, cfg) = connected().await;
    for tab in 1..=3 {
        worker.run(execute(cfg.id, tab, "SELECT 1", false)).await;
    }
    assert_eq!(*db.sessions.lock().unwrap(), 3);
    db.close_hangs.store(true, Ordering::SeqCst);
    let start = Instant::now();
    worker.run(disconnect(cfg.id)).await;
    let took = start.elapsed();
    assert!(took < CLOSE_TIMEOUT * 3 / 2, "{took:?}");
}

#[tokio::test]
async fn requests_before_connecting_fail() {
    let db = Arc::new(FakeDatabase::default());
    let (worker, _, _) = worker(&db);
    let resp = worker.run(Request::ListDatabases(1)).await;
    assert!(matches!(resp, Response::Databases(1, Err(e)) if e == "Not connected"));
}

#[tokio::test]
async fn an_empty_password_is_saved_as_one() {
    let db = Arc::new(FakeDatabase::default());
    let (worker, _, secrets) = worker(&db);
    secrets.set(7, "old").unwrap();
    let resp = worker
        .run(Request::SavePassword(7, Some(String::new())))
        .await;
    assert!(
        matches!(resp, Response::PasswordSaved(7, Ok(()))),
        "{resp:?}"
    );
    assert_eq!(secrets.get(7).unwrap().as_deref(), Some(""));
    let resp = worker.run(Request::SavePassword(7, None)).await;
    assert!(
        matches!(resp, Response::PasswordRemoved(7, Ok(()))),
        "{resp:?}"
    );
    assert_eq!(secrets.get(7).unwrap(), None);
}

#[tokio::test]
async fn connecting_without_a_saved_password_needs_one() {
    let db = Arc::new(FakeDatabase::default());
    let (worker, connector, secrets) = worker(&db);
    let cfg = ConnectionConfig::new(DriverKind::MariaDb);
    let connect = || connect_with(&cfg, true, next_attempt());
    let resp = worker.run(connect()).await;
    assert!(
        matches!(resp, Response::NeedPassword(id, NoPassword::NotFound) if id == cfg.id),
        "{resp:?}"
    );
    assert!(connector.connects.lock().unwrap().is_empty());

    // Known to be empty is something else.
    secrets.set(cfg.id, "").unwrap();
    let resp = worker.run(connect()).await;
    assert!(matches!(resp, Response::Connected(_, Ok(_))), "{resp:?}");
}

/// Gives each connect the next database, when the test lets it.
struct Gated {
    connects: Mutex<Vec<(Arc<FakeDatabase>, tokio::sync::oneshot::Receiver<()>)>>,
    begun: Mutex<usize>,
}

#[async_trait::async_trait]
impl Connector for Gated {
    async fn connect(&self, _: &ConnectionConfig) -> Result<Arc<dyn Database>, DbError> {
        *self.begun.lock().unwrap() += 1;
        let (db, gate) = self.connects.lock().unwrap().remove(0);
        let _ = gate.await;
        Ok(db)
    }
}

/// Two connects to a server each, that both wait.
struct TwoConnects {
    worker: Worker,
    connector: Arc<Gated>,
    cfg: ConnectionConfig,
    old: Arc<FakeDatabase>,
    new: Arc<FakeDatabase>,
    /// To let the old and the new one go on.
    go: [Option<tokio::sync::oneshot::Sender<()>>; 2],
}

impl TwoConnects {
    fn new() -> Self {
        let [old, new] = [(); 2].map(|()| Arc::new(FakeDatabase::default()));
        let (go_old, old_gate) = tokio::sync::oneshot::channel();
        let (go_new, new_gate) = tokio::sync::oneshot::channel();
        let connects = vec![(old.clone(), old_gate), (new.clone(), new_gate)];
        let connector = Arc::new(Gated {
            connects: Mutex::new(connects),
            begun: Mutex::default(),
        });
        Self {
            worker: Worker::new(Ports {
                connector: connector.clone(),
                ..ports()
            }),
            connector,
            cfg: ConnectionConfig::new(DriverKind::MariaDb),
            old,
            new,
            go: [Some(go_old), Some(go_new)],
        }
    }

    /// Starts a connect, up to where it waits for the server.
    async fn start(&self, attempt: u64) -> tokio::task::JoinHandle<Response> {
        let before = *self.connector.begun.lock().unwrap();
        let request = connect_with(&self.cfg, false, attempt);
        let connect = tokio::spawn(self.worker.run(request));
        while *self.connector.begun.lock().unwrap() == before {
            tokio::task::yield_now().await;
        }
        connect
    }

    async fn end(&self, up_to: u64) {
        let conn = self.cfg.id;
        self.worker.run(Request::Disconnect { conn, up_to }).await;
    }

    /// Runs SQL on the connection there is, and says which server got it.
    async fn reaches(&self, tab: TabId) -> Option<&str> {
        let sql = format!("SELECT {tab}");
        self.worker
            .run(execute(self.cfg.id, tab, &sql, false))
            .await;
        match (
            executed(&self.old).contains(&sql),
            executed(&self.new).contains(&sql),
        ) {
            (true, false) => Some("old"),
            (false, true) => Some("new"),
            (false, false) => None,
            (true, true) => panic!("both"),
        }
    }
}

#[tokio::test]
async fn an_older_connect_does_not_replace_a_newer_connection() {
    let mut two = TwoConnects::new();
    let old = two.start(1).await;
    let new = two.start(2).await;
    two.go[1].take().unwrap().send(()).unwrap();
    assert!(matches!(new.await.unwrap(), Response::Connected(_, Ok(_))));
    two.go[0].take().unwrap().send(()).unwrap();
    let answer = old.await.unwrap();
    assert_eq!(two.reaches(1).await, Some("new"), "{answer:?}");
    assert!(matches!(answer, Response::Connected(_, Err(_))));
    assert!(closed(&two.old) && !closed(&two.new));
}

#[tokio::test]
async fn an_older_connect_is_closed_also_when_the_newer_one_is_still_out() {
    let mut two = TwoConnects::new();
    let old = two.start(1).await;
    let new = two.start(2).await;
    two.go[0].take().unwrap().send(()).unwrap();
    assert!(matches!(old.await.unwrap(), Response::Connected(_, Err(_))));
    assert_eq!(two.reaches(1).await, None);
    assert!(closed(&two.old));
    two.go[1].take().unwrap().send(()).unwrap();
    assert!(matches!(new.await.unwrap(), Response::Connected(_, Ok(_))));
    assert_eq!(two.reaches(2).await, Some("new"));
}

#[tokio::test]
async fn a_newer_connect_closes_the_connection_there_is() {
    let mut two = TwoConnects::new();
    two.go.iter_mut().for_each(|go| drop(go.take()));
    two.start(1).await.await.unwrap();
    assert_eq!(two.reaches(1).await, Some("old"));
    two.start(2).await.await.unwrap();
    assert!(closed(&two.old));
    assert_eq!(executed(&two.old).last().unwrap(), "CLOSE");
    // The tab gets a session on the new one.
    two.worker
        .run(execute(two.cfg.id, 1, "SELECT 5", false))
        .await;
    assert_eq!(executed(&two.new), ["SELECT 5"]);
}

#[tokio::test]
async fn a_disconnect_ends_a_connect_that_is_still_out() {
    let mut two = TwoConnects::new();
    let old = two.start(1).await;
    two.end(1).await;
    two.go[0].take().unwrap().send(()).unwrap();
    assert!(matches!(old.await.unwrap(), Response::Connected(_, Err(_))));
    assert!(closed(&two.old));
    assert_eq!(two.reaches(1).await, None);
}

/// The tasks run on several threads, so requests can come in another order than
/// they were sent in.
#[tokio::test]
async fn a_connect_that_comes_after_its_disconnect_is_not_made() {
    let two = TwoConnects::new();
    two.end(1).await;
    let answer = two.worker.run(connect_with(&two.cfg, true, 1)).await;
    assert!(
        matches!(answer, Response::Connected(_, Err(_))),
        "{answer:?}"
    );
    assert_eq!(*two.connector.begun.lock().unwrap(), 0);
}

#[tokio::test]
async fn a_disconnect_that_comes_after_a_newer_connect_leaves_that_alone() {
    let mut two = TwoConnects::new();
    two.go.iter_mut().for_each(|go| drop(go.take()));
    two.start(2).await.await.unwrap();
    assert_eq!(two.reaches(1).await, Some("old"));
    two.end(1).await;
    assert!(!closed(&two.old));
    assert!(!executed(&two.old).contains(&"CLOSE".to_string()));
    assert_eq!(two.reaches(2).await, Some("old"));
}
