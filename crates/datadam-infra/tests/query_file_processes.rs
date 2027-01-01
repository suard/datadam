//! Real processes that save queries in one file at the same time, as two windows
//! of Datadam do.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use datadam_core::domain::{DriverKind, QueryChange, QueryHome};
use datadam_core::ports::QueryStore;
use datadam_infra::FileQueryStore;

const FILE: &str = "DATADAM_TEST_QUERY_FILE";
const NAME: &str = "DATADAM_TEST_QUERY_NAME";
const COUNT: &str = "DATADAM_TEST_QUERY_COUNT";

fn add(name: String) -> QueryChange {
    QueryChange::Add {
        name,
        home: QueryHome {
            conn: 1,
            conn_name: "Shop".into(),
            driver: DriverKind::MariaDb,
            database: None,
        },
        sql: "SELECT 1".into(),
        replace: None,
    }
}

/// Not a test of its own: this is what the other processes do.
#[test]
fn writer() {
    let Some(file) = std::env::var_os(FILE) else {
        return;
    };
    let store = FileQueryStore::at(Some(file.into()));
    let name = std::env::var(NAME).unwrap();
    let count: usize = std::env::var(COUNT).unwrap().parse().unwrap();
    for i in 0..count {
        store.change(add(format!("{name}{i}"))).unwrap();
    }
}

/// This very program, for [`writer`] alone.
fn start(file: &Path, name: &str, count: usize) -> Child {
    Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "writer"])
        .env("HOME", file.parent().unwrap())
        .env(FILE, file)
        .env(NAME, name)
        .env(COUNT, count.to_string())
        .stdout(Stdio::null())
        .spawn()
        .unwrap()
}

struct Folder(PathBuf);

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn processes_that_save_at_once_lose_nothing_also_when_one_is_killed() {
    const EACH: usize = 40;
    let name = format!("datadam-query-processes-{}", std::process::id());
    let folder = Folder(std::env::temp_dir().join(name));
    std::fs::create_dir(&folder.0).unwrap();
    let file = folder.0.join("queries.json");
    let store = FileQueryStore::at(Some(file.clone()));
    let names = |start: &str| {
        let queries = store.list().expect("it can be read at any moment");
        queries.iter().filter(|q| q.name.starts_with(start)).count()
    };

    let mut killed = start(&file, "killed", usize::MAX);
    let mut writers = [start(&file, "a", EACH), start(&file, "b", EACH)];
    let begun = Instant::now();
    while names("killed") < 5 {
        assert!(
            begun.elapsed() < Duration::from_secs(30),
            "it saves nothing"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    killed.kill().unwrap();
    killed.wait().unwrap();
    for writer in &mut writers {
        assert!(writer.wait().unwrap().success());
    }
    assert_eq!((names("a"), names("b")), (EACH, EACH));
    // Its lock went with it.
    store.change(add("after".into())).unwrap();
    assert_eq!(names("after"), 1);
}
