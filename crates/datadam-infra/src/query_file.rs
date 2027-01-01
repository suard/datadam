//! The saved queries as JSON, beside the saved connections. An older Datadam
//! does not know this file and leaves it alone.

use std::fs::{File, TryLockError};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use datadam_core::domain::{QueryChange, QueryChanged, SavedQuery};
use datadam_core::error::QueryError;
use datadam_core::ports::QueryStore;
use datadam_core::usecase::saved_queries::apply;

use crate::private_file;

/// Goes up when this version would lose something of what a newer one writes.
const VERSION: u32 = 1;

/// How long a change waits for another one, also of another Datadam.
const PATIENCE: Duration = Duration::from_secs(5);

/// The saved queries as a JSON file.
pub struct FileQueryStore {
    path: Option<PathBuf>,
    patience: Duration,
}

impl FileQueryStore {
    /// `queries.json` in the OS config directory.
    pub fn system() -> Self {
        Self::at(private_file::in_config_dir("queries.json"))
    }

    /// A store at `path`; with `None` nothing can be saved.
    pub fn at(path: Option<PathBuf>) -> Self {
        Self {
            path,
            patience: PATIENCE,
        }
    }

    fn path(&self) -> Result<&Path, String> {
        let path = self.path.as_deref();
        path.ok_or_else(|| "There is no folder to keep saved queries in".into())
    }
}

#[derive(Deserialize)]
struct Version {
    version: u32,
}

#[derive(Serialize, Deserialize)]
struct Saved<Q> {
    version: u32,
    queries: Q,
}

/// Why the queries could not be read. It never has SQL in it.
enum Unread {
    /// The file is damaged or from a newer version: that does not pass.
    Unusable(String),
    /// The system did not give it, such as without the right to read it.
    Failed(String),
}

impl Unread {
    fn why(self) -> String {
        match self {
            Self::Unusable(why) | Self::Failed(why) => why,
        }
    }
}

/// What is in the file.
fn read(path: &Path) -> Result<Vec<SavedQuery>, Unread> {
    let because = |why: String| {
        format!(
            "The saved queries in {} can't be read: {why}",
            path.display()
        )
    };
    let text = match std::fs::read(path) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        text => text.map_err(|e| Unread::Failed(because(e.to_string())))?,
    };
    // The error of the parser can quote a value.
    let damaged = |e: serde_json::Error| {
        Unread::Unusable(because(format!(
            "the file is damaged at line {}, column {}",
            e.line(),
            e.column()
        )))
    };
    // A newer file can have another form: look at its version alone.
    let Version { version } = serde_json::from_slice(&text).map_err(damaged)?;
    if version > VERSION {
        return Err(Unread::Unusable(because(
            "a newer Datadam wrote the file".into(),
        )));
    }
    let saved: Saved<Vec<SavedQuery>> = serde_json::from_slice(&text).map_err(damaged)?;
    Ok(saved.queries)
}

fn write(path: &Path, queries: &[SavedQuery]) -> Result<()> {
    let version = VERSION;
    let text = serde_json::to_string_pretty(&Saved { version, queries })?;
    private_file::write(path, &text)
}

/// Waits until no one else changes the file at `path`. The lock goes when the
/// answer is dropped, also after a crash.
fn lock(path: &Path, patience: Duration) -> Result<File> {
    if let Some(dir) = path.parent() {
        private_file::create_private_dir(dir)?;
    }
    // Not the file itself: a save puts another one in its place.
    let lock = path.with_extension("lock");
    let mut options = File::options();
    options.write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let failed = || format!("Locking {} failed", lock.display());
    let file = options.open(&lock).with_context(failed)?;
    let start = Instant::now();
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(TryLockError::WouldBlock) if start.elapsed() < patience => {
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(TryLockError::WouldBlock) => {
                anyhow::bail!("Another Datadam is busy with the saved queries. Try again.")
            }
            Err(TryLockError::Error(e)) => return Err(e).with_context(failed),
        }
    }
}

impl QueryStore for FileQueryStore {
    fn list(&self) -> Result<Vec<SavedQuery>, String> {
        read(self.path()?).map_err(Unread::why)
    }

    fn change(&self, change: QueryChange) -> Result<QueryChanged, QueryError> {
        let failed = |e: anyhow::Error| QueryError::Failed(format!("{e:#}"));
        let path = self.path().map_err(QueryError::Failed)?;
        let _lock = lock(path, self.patience).map_err(failed)?;
        let mut queries = match read(path) {
            Ok(queries) => queries,
            // Only a new query has nothing to do with what is in the file.
            Err(Unread::Unusable(_)) if matches!(change, QueryChange::Add { .. }) => {
                return start_again(path, change);
            }
            Err(unread) => return Err(QueryError::Failed(unread.why())),
        };
        let before = queries.clone();
        let query = apply(&mut queries, change).map_err(QueryError::Refused)?;
        if queries != before {
            write(path, &queries).map_err(failed)?;
        }
        Ok(QueryChanged {
            query,
            set_aside: None,
        })
    }
}

/// Makes the change in a new file, and keeps the one that can't be read.
fn start_again(path: &Path, change: QueryChange) -> Result<QueryChanged, QueryError> {
    let mut queries = Vec::new();
    // First, as a refused change leaves the file where it is.
    let query = apply(&mut queries, change).map_err(QueryError::Refused)?;
    let kept = private_file::set_aside(path)
        .map_err(|e| QueryError::Failed(format!("{e:#}")))?
        .display()
        .to_string();
    write(path, &queries).map_err(|e| {
        QueryError::Failed(format!(
            "{e:#}. The saved queries that can't be read are kept in {kept}"
        ))
    })?;
    Ok(QueryChanged {
        query,
        set_aside: Some(kept),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TempDir;
    use datadam_core::domain::{DriverKind, QueryHome, QueryRefused};

    fn add(name: &str, replace: Option<u64>) -> QueryChange {
        QueryChange::Add {
            name: name.into(),
            home: QueryHome {
                conn: 7,
                conn_name: "Shop".into(),
                driver: DriverKind::Postgres,
                database: Some("shop".into()),
            },
            sql: format!("SELECT '{name}'"),
            replace,
        }
    }

    fn file(dir: &TempDir) -> PathBuf {
        dir.path().join("queries.json")
    }

    fn store(dir: &TempDir) -> FileQueryStore {
        FileQueryStore::at(Some(file(dir)))
    }

    fn saved(store: &FileQueryStore, name: &str) -> SavedQuery {
        store.change(add(name, None)).unwrap().query.unwrap()
    }

    /// The names in the folder, in order.
    fn names(dir: &TempDir) -> Vec<String> {
        let mut names: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    fn failure(result: Result<QueryChanged, QueryError>) -> String {
        match result {
            Err(QueryError::Failed(why)) => why,
            other => panic!("{other:?}"),
        }
    }

    const NEWER: &[u8] = br#"{"version":2,"queries":{"Shop":["SELECT 'hidden'"]}}"#;
    const WRONG_TYPE: &[u8] =
        br#"{"version":1,"queries":[{"id":"SELECT 'hidden'","name":"Orders"}]}"#;
    const UNREADABLE: [&[u8]; 6] = [
        b"{ broken",
        b"\xff\xfe",
        b"",
        br#"{"queries":[]}"#,
        NEWER,
        WRONG_TYPE,
    ];

    #[test]
    fn a_query_is_there_after_a_restart() {
        let dir = TempDir::new();
        assert_eq!(store(&dir).list().unwrap(), []);
        let first = saved(&store(&dir), "Orders");
        let second = saved(&store(&dir), "Größen\n\"x\"");
        assert_eq!(store(&dir).list().unwrap(), [first.clone(), second.clone()]);
        let id = first.id;
        store(&dir).change(QueryChange::Delete { id }).unwrap();
        assert_eq!(store(&dir).list().unwrap(), [second]);
    }

    #[test]
    fn the_file_keeps_its_format() {
        let dir = TempDir::new();
        let text = r#"{
  "version": 1,
  "queries": [
    {
      "id": 3,
      "name": "Orders",
      "conn": 7,
      "conn_name": "Shop",
      "driver": "Postgres",
      "conn_deleted": false,
      "database": "shop",
      "sql": "SELECT 1",
      "change": 4,
      "opened": 9
    }
  ]
}"#;
        std::fs::write(file(&dir), text).unwrap();
        let rename = |name: &str| QueryChange::Rename {
            id: 3,
            name: name.into(),
        };
        store(&dir).change(rename("Old orders")).unwrap();
        let expected = text
            .replace("Orders", "Old orders")
            .replace("\"change\": 4", "\"change\": 5");
        assert_eq!(std::fs::read_to_string(file(&dir)).unwrap(), expected);
    }

    #[test]
    fn two_windows_that_save_at_once_lose_nothing() {
        const EACH: usize = 60;
        let dir = TempDir::new();
        let shared = saved(&store(&dir), "Shared").id;
        std::thread::scope(|scope| {
            for window in ["a", "b"] {
                let store = store(&dir);
                scope.spawn(move || {
                    for n in 0..EACH {
                        saved(&store, &format!("{window}{n}"));
                        store.change(QueryChange::Opened { id: shared }).unwrap();
                    }
                });
            }
        });
        let queries = store(&dir).list().unwrap();
        assert_eq!(queries.len(), 1 + 2 * EACH);
        // Each change knew of all before it.
        let last = queries.iter().map(|query| query.opened).max();
        let first = 1;
        assert_eq!(last, Some(first + 4 * EACH as u64));
    }

    #[test]
    fn the_second_of_two_saves_knows_of_the_first() {
        let dir = TempDir::new();
        let (one, other) = (store(&dir), store(&dir));
        let SavedQuery { id, change, .. } = saved(&one, "Orders");
        let update = |sql: &str| QueryChange::Update {
            id,
            seen: Some(change),
            sql: sql.into(),
            home: None,
        };
        one.change(update("SELECT 2")).unwrap();
        let second = other.change(update("SELECT 3"));
        assert_eq!(
            second,
            Err(QueryError::Refused(QueryRefused::ChangedElsewhere))
        );
        assert_eq!(one.list().unwrap()[0].sql, "SELECT 2");
    }

    #[test]
    fn a_lock_that_stays_taken_is_an_error() {
        let dir = TempDir::new();
        let store = FileQueryStore {
            patience: Duration::from_millis(50),
            ..store(&dir)
        };
        let first = saved(&store, "Orders");
        let taken = lock(&file(&dir), Duration::ZERO).unwrap();
        assert_eq!(
            failure(store.change(add("Customers", None))),
            "Another Datadam is busy with the saved queries. Try again."
        );
        // Looking does not wait.
        assert_eq!(store.list().unwrap(), [first]);
        drop(taken);
        saved(&store, "Customers");
    }

    #[test]
    fn a_change_waits_for_the_lock() {
        let dir = TempDir::new();
        let taken = lock(&file(&dir), Duration::ZERO).unwrap();
        std::thread::scope(|scope| {
            let waiting = scope.spawn(|| saved(&store(&dir), "Orders"));
            std::thread::sleep(Duration::from_millis(100));
            assert_eq!(store(&dir).list().unwrap(), []);
            drop(taken);
            waiting.join().unwrap();
        });
        assert_eq!(store(&dir).list().unwrap().len(), 1);
    }

    #[test]
    fn a_new_query_keeps_the_file_that_cannot_be_read() {
        for content in UNREADABLE {
            let dir = TempDir::new();
            std::fs::write(file(&dir), content).unwrap();
            let changed = store(&dir).change(add("Orders", None)).unwrap();
            let kept = changed.set_aside.unwrap();
            assert_eq!(std::fs::read(&kept).unwrap(), content);
            assert!(kept.contains("queries-unreadable-"), "{kept}");
            assert_eq!(store(&dir).list().unwrap(), [changed.query.unwrap()]);
            // The next one is a normal one.
            let next = store(&dir).change(add("Customers", None)).unwrap();
            assert_eq!(next.set_aside, None);
            assert_eq!(names(&dir).len(), 3, "{:?}", names(&dir));
        }
    }

    #[test]
    fn nothing_else_touches_a_file_that_cannot_be_read() {
        let changes = [
            QueryChange::Opened { id: 3 },
            QueryChange::Delete { id: 3 },
            QueryChange::Rename {
                id: 3,
                name: "Orders".into(),
            },
            QueryChange::Update {
                id: 3,
                seen: None,
                sql: "SELECT 1".into(),
                home: None,
            },
            QueryChange::ConnectionDeleted {
                conn: 7,
                name: "Shop".into(),
                keep: false,
            },
            // Refused, so there is nothing to make room for.
            add("", None),
        ];
        for content in UNREADABLE {
            let dir = TempDir::new();
            std::fs::write(file(&dir), content).unwrap();
            let why = store(&dir).list().unwrap_err();
            assert!(why.contains("can't be read"), "{why}");
            assert!(!why.contains("hidden"), "{why}");
            for change in &changes {
                let result = store(&dir).change(change.clone());
                match change {
                    QueryChange::Add { .. } => {
                        assert_eq!(result, Err(QueryError::Refused(QueryRefused::BadName)));
                    }
                    _ => assert_eq!(failure(result), why),
                }
            }
            assert_eq!(std::fs::read(file(&dir)).unwrap(), content);
            assert_eq!(names(&dir), ["queries.json", "queries.lock"]);
        }
    }

    #[test]
    fn a_newer_file_says_so() {
        let dir = TempDir::new();
        std::fs::write(file(&dir), NEWER).unwrap();
        let why = store(&dir).list().unwrap_err();
        assert!(why.ends_with("a newer Datadam wrote the file"), "{why}");
    }

    #[test]
    fn a_write_that_fails_leaves_the_old_file() {
        let dir = TempDir::new();
        let first = saved(&store(&dir), "Orders");
        // A folder in the place of the temporary file.
        let in_the_way = file(&dir).with_extension("json.tmp");
        std::fs::create_dir(&in_the_way).unwrap();
        let why = failure(store(&dir).change(add("Customers", None)));
        assert!(why.contains("Writing to"), "{why}");
        assert_eq!(store(&dir).list().unwrap(), [first]);

        std::fs::write(file(&dir), "{ broken").unwrap();
        let why = failure(store(&dir).change(add("Customers", None)));
        let kept = names(&dir)
            .into_iter()
            .find(|name| name.starts_with("queries-unreadable-"))
            .unwrap();
        assert!(why.ends_with(&kept), "{why}");
        assert_eq!(std::fs::read(dir.path().join(kept)).unwrap(), b"{ broken");
    }

    #[test]
    fn what_a_crash_left_behind_is_in_no_ones_way() {
        let dir = TempDir::new();
        let first = saved(&store(&dir), "Orders");
        std::fs::write(file(&dir).with_extension("json.tmp"), "{ \"vers").unwrap();
        assert_eq!(store(&dir).list().unwrap(), std::slice::from_ref(&first));
        let second = saved(&store(&dir), "Customers");
        assert_eq!(store(&dir).list().unwrap(), [first, second]);
    }

    #[test]
    fn a_connection_without_queries_makes_no_file() {
        let dir = TempDir::new();
        let gone = QueryChange::ConnectionDeleted {
            conn: 7,
            name: "Shop".into(),
            keep: true,
        };
        store(&dir).change(gone).unwrap();
        assert!(!file(&dir).exists());
    }

    #[test]
    fn without_a_folder_nothing_is_saved() {
        let store = FileQueryStore::at(None);
        let why = store.list().unwrap_err();
        assert_eq!(failure(store.change(add("Orders", None))), why);
    }

    #[cfg(unix)]
    #[test]
    fn only_the_owner_may_read_it() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TempDir::new();
        let config = dir.path().join("new");
        let path = config.join("queries.json");
        saved(&FileQueryStore::at(Some(path.clone())), "Orders");
        let mode = |path: &Path| path.metadata().unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&path), 0o600);
        assert_eq!(mode(&config.join("queries.lock")), 0o600);
        assert_eq!(mode(&config), 0o700);
    }

    /// That can pass, so the queries are not put out of sight.
    #[cfg(unix)]
    #[test]
    fn a_file_that_may_not_be_opened_stays_where_it_is() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TempDir::new();
        let first = saved(&store(&dir), "Orders");
        let mode = |mode| {
            std::fs::set_permissions(file(&dir), std::fs::Permissions::from_mode(mode)).unwrap();
        };
        mode(0o000);
        let why = failure(store(&dir).change(add("Customers", None)));
        assert!(why.contains("can't be read"), "{why}");
        assert_eq!(names(&dir), ["queries.json", "queries.lock"]);
        mode(0o600);
        assert_eq!(store(&dir).list().unwrap(), [first]);
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_that_may_not_be_written_is_an_error() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TempDir::new();
        let first = saved(&store(&dir), "Orders");
        let mode = |mode| {
            std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(mode)).unwrap();
        };
        mode(0o500);
        let result = store(&dir).change(add("Customers", None));
        mode(0o700);
        failure(result);
        assert_eq!(store(&dir).list().unwrap(), [first]);
    }
}
