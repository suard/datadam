//! Saved passwords encrypted in `passwords.json`, with one key for all of
//! them in the keychain. macOS asks for a keychain item again after every
//! update, so one item means one question.
//!
//! Until version 0.3.0 each password had a keychain item of its own. Such an
//! old item moves to the file when its password is first used.
//!
//! All calls block, and may wait for the user's answer to a question.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use datadam_core::domain::ConnId;
use datadam_core::error::SecretError;
use datadam_core::ports::SecretStore;

use crate::keychain::account;
use crate::password_file::{self, Contents, Key, PasswordFile};

const KEY_ACCOUNT: &str = "passwords-key";

/// Text items in a keychain, by account name.
pub trait KeychainItems: Send + Sync {
    /// Asks nothing.
    fn exists(&self, account: &str) -> Result<bool, SecretError>;
    /// May ask. `None` only when there certainly is no such item.
    fn read(&self, account: &str) -> Result<Option<String>, SecretError>;
    /// Makes the item, in place of one that is there. Asks nothing.
    fn write(&self, account: &str, text: &str) -> Result<(), SecretError>;
    /// Asks nothing; a missing item is fine. An item that is still there
    /// afterwards is an error.
    fn remove(&self, account: &str) -> Result<(), SecretError>;
}

/// The [`SecretStore`] with one keychain item for all passwords.
pub struct EncryptedStore {
    path: Option<PathBuf>,
    items: Arc<dyn KeychainItems>,
    key: Mutex<KeyState>,
    requests: Mutex<Requests>,
}

/// What the keychain said about the key.
#[derive(Clone)]
enum Found {
    Key(Arc<Key>),
    /// There certainly is none.
    Nothing,
    /// The item was read, and it is not a key.
    Malformed,
}

type Question = OnceLock<Result<Found, SecretError>>;

#[derive(Default)]
struct KeyState {
    known: Option<Arc<Key>>,
    /// The question that is open now. Whoever needs the key waits for it.
    question: Option<Arc<Question>>,
}

/// Numbers the requests, so that a request that waited for a question knows
/// whether a later one changed the same password.
#[derive(Default)]
struct Requests {
    last: u64,
    changes: HashMap<ConnId, u64>,
}

impl EncryptedStore {
    /// With the encrypted passwords at `path`, and the key and the old items
    /// in `items`. Without a path nothing can be saved.
    pub fn at(path: Option<PathBuf>, items: Arc<dyn KeychainItems>) -> Self {
        Self {
            path,
            items,
            key: Mutex::default(),
            requests: Mutex::default(),
        }
    }

    /// The passwords of this user, with the key in the login keychain.
    #[cfg(target_os = "macos")]
    pub fn system() -> Self {
        Self::at(
            crate::private_file::in_config_dir("passwords.json"),
            Arc::new(crate::MacKeychain::system()),
        )
    }

    fn path(&self) -> Result<&Path, SecretError> {
        self.path
            .as_deref()
            .ok_or_else(|| SecretError::Unavailable("there is no folder for the passwords".into()))
    }

    /// Numbers a request that starts now.
    fn start(&self, id: ConnId, changes: bool) -> u64 {
        let mut requests = lock(&self.requests);
        requests.last += 1;
        let number = requests.last;
        if changes {
            requests.changes.insert(id, number);
        }
        number
    }

    /// Whether a later request changes the same password.
    fn overtaken(&self, id: ConnId, number: u64) -> bool {
        let requests = lock(&self.requests);
        requests.changes.get(&id).is_some_and(|last| *last > number)
    }

    /// The key from memory if `fits` accepts it, and else from the keychain.
    /// Everyone who needs it at the same time shares one question.
    fn find_key(&self, fits: impl Fn(&Key) -> bool) -> Result<Found, SecretError> {
        let question = {
            let mut state = lock(&self.key);
            if let Some(key) = state.known.as_ref().filter(|key| fits(key)) {
                return Ok(Found::Key(key.clone()));
            }
            state.question.get_or_insert_default().clone()
        };
        let answer = question.get_or_init(|| {
            Ok(match self.items.read(KEY_ACCOUNT)? {
                None => Found::Nothing,
                Some(text) => {
                    Key::parse(&text).map_or(Found::Malformed, |key| Found::Key(Arc::new(key)))
                }
            })
        });
        let mut state = lock(&self.key);
        // The first one here closes the question, so the next try asks again.
        if state
            .question
            .as_ref()
            .is_some_and(|open| Arc::ptr_eq(open, &question))
        {
            state.question = None;
            match answer {
                Ok(Found::Key(key)) => state.known = Some(key.clone()),
                Ok(Found::Nothing | Found::Malformed) => state.known = None,
                Err(_) => {}
            }
        }
        answer.clone()
    }

    /// Makes a key and checks that the keychain has it. Only for when there
    /// certainly is no usable one: a new key makes the old passwords useless.
    fn make_key(&self) -> Result<Arc<Key>, SecretError> {
        let key = Arc::new(Key::random()?);
        self.items.write(KEY_ACCOUNT, &key.text)?;
        if self.items.read(KEY_ACCOUNT)?.as_ref() != Some(&key.text) {
            return Err(SecretError::Other(
                "The keychain did not keep the key".into(),
            ));
        }
        lock(&self.key).known = Some(key.clone());
        Ok(key)
    }

    /// Reads the password from the file.
    fn read_entry(&self, path: &Path, id: ConnId) -> Result<Option<String>, SecretError> {
        let mut contents = password_file::read(path)?;
        loop {
            if contents == Contents::Missing && self.items.exists(KEY_ACCOUNT)? {
                // Another Datadam may be writing it right now.
                let _lock = password_file::lock(path)?;
                contents = password_file::read(path)?;
                if contents == Contents::Missing {
                    return Err(SecretError::Lost);
                }
            }
            let file = match contents {
                Contents::Missing => return Ok(None),
                Contents::Damaged => return Err(SecretError::Lost),
                Contents::Newer => return Err(newer()),
                Contents::Usable(file) => file,
            };
            let entry = match file.passwords.get(&id) {
                Some(Some(entry)) => entry,
                None if file.incomplete => return Err(SecretError::Lost),
                None | Some(None) => return Ok(None),
            };
            if let Found::Key(key) = self.find_key(|key| key.id == file.key_id)?
                && key.id == file.key_id
            {
                return key.open(id, entry).map(Some).ok_or(SecretError::Lost);
            }
            // Another Datadam may have started a new file during the question.
            contents = password_file::read(path)?;
            if matches!(&contents, Contents::Usable(now) if now.key_id == file.key_id) {
                return Err(SecretError::Lost);
            }
        }
    }

    /// Writes the password to the file, checks it, and removes the old item.
    /// Does nothing when a later request changed the password. A `moving`
    /// password comes from the old item, so it is outdated when that is gone.
    fn save(
        &self,
        id: ConnId,
        password: &str,
        number: u64,
        moving: bool,
    ) -> Result<(), SecretError> {
        let path = self.path()?;
        // Before a question that would be for nothing.
        if password_file::read(path)? == Contents::Newer {
            return Err(newer());
        }
        let mut found = self.find_key(|_| true)?;
        let mut asked_again = false;
        loop {
            let locked = password_file::lock(path)?;
            if self.overtaken(id, number) || moving && !self.items.exists(&account(id))? {
                return Ok(());
            }
            let contents = password_file::read(path)?;
            if contents == Contents::Newer {
                return Err(newer());
            }
            let key_is_there = self.items.exists(KEY_ACCOUNT)?;
            let changed = key_is_there == matches!(found, Found::Nothing);
            let fits = match (&found, &contents) {
                (Found::Key(key), Contents::Usable(file)) => key.id == file.key_id,
                (_, Contents::Usable(_)) => false,
                _ => true,
            };
            if !asked_again && (changed || !fits) {
                // Another Datadam may have made a key since. The lock is not
                // held during a question.
                drop(locked);
                asked_again = true;
                found = self.find_key(|_| false)?;
                continue;
            }
            if changed {
                return Err(SecretError::Other(
                    "The key in the keychain keeps changing".into(),
                ));
            }
            let key = match &found {
                Found::Key(key) => key.clone(),
                Found::Nothing | Found::Malformed => self.make_key()?,
            };
            let mut file = match contents {
                Contents::Usable(file) if fits => file,
                // A key without a file had one before.
                Contents::Missing => PasswordFile::new(&key.id, key_is_there),
                _ => {
                    password_file::set_aside(path)?;
                    PasswordFile::new(&key.id, true)
                }
            };
            file.passwords.insert(id, Some(key.seal(id, password)?));
            file.write(path)?;
            check(path, &key, id, password)?;
            // Under the lock, so that no other Datadam still moves it.
            return self.items.remove(&account(id));
        }
    }
}

impl SecretStore for EncryptedStore {
    fn get(&self, id: ConnId) -> Result<Option<String>, SecretError> {
        let path = self.path()?;
        let number = self.start(id, false);
        let old = account(id);
        // An old item beside an entry means that someone went back to 0.3.0
        // and saved a newer password there.
        if self.items.exists(&old)?
            && let Some(password) = self.items.read(&old)?
        {
            if let Err(e) = self.save(id, &password, number, true) {
                eprintln!("Saved password {id} stays in its own keychain item for now: {e}");
            }
            return Ok(Some(password));
        }
        self.read_entry(path, id)
    }

    fn set(&self, id: ConnId, password: &str) -> Result<(), SecretError> {
        let number = self.start(id, true);
        self.save(id, password, number, false)
    }

    /// Never needs the key, so it never asks.
    fn delete(&self, id: ConnId) -> Result<(), SecretError> {
        let path = self.path()?;
        self.start(id, true);
        let locked = password_file::lock(path);
        let old = self.items.remove(&account(id));
        let entry = locked.and_then(|_locked| remove_entry(path, id));
        old.and(entry)
    }
}

/// Whether the password can be read back from the disk.
fn check(path: &Path, key: &Key, id: ConnId, password: &str) -> Result<(), SecretError> {
    if let Contents::Usable(file) = password_file::read(path)?
        && let Some(Some(entry)) = file.passwords.get(&id)
        && key.open(id, entry).as_deref() == Some(password)
    {
        return Ok(());
    }
    Err(SecretError::Other(
        "The saved password did not come back from the file".into(),
    ))
}

/// The caller holds the lock.
fn remove_entry(path: &Path, id: ConnId) -> Result<(), SecretError> {
    let mut file = match password_file::read(path)? {
        Contents::Missing => return Ok(()),
        Contents::Newer => return Err(newer()),
        Contents::Damaged => {
            return Err(SecretError::Other(
                "The file with the saved passwords is damaged".into(),
            ));
        }
        Contents::Usable(file) => file,
    };
    if file.incomplete {
        // Without this it would count as lost.
        file.passwords.insert(id, None);
    } else if file.passwords.remove(&id).is_none() {
        return Ok(());
    }
    file.write(path)
}

fn newer() -> SecretError {
    SecretError::Other("A newer Datadam wrote the saved passwords".into())
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use std::sync::Condvar;
    use std::time::{Duration, Instant};

    use super::*;
    use crate::testing::TempDir;

    /// A keychain in memory. Reading is what macOS asks a question for.
    #[derive(Default)]
    struct Fake {
        state: Mutex<State>,
        changed: Condvar,
    }

    #[derive(Default)]
    struct State {
        items: HashMap<String, String>,
        /// The accounts that were read, in order.
        reads: Vec<String>,
        refuse: bool,
        /// The account whose question stays open.
        hold: Option<String>,
        /// The call, e.g. `read passwords-key`, and how many of them go well
        /// before one fails.
        fail: Option<(String, usize)>,
    }

    fn refused() -> SecretError {
        SecretError::Other("User interaction is not allowed".into())
    }

    impl Fake {
        fn state(&self) -> MutexGuard<'_, State> {
            lock(&self.state)
        }

        fn item(&self, account: &str) -> Option<String> {
            self.state().items.get(account).cloned()
        }

        fn put(&self, account: &str, text: &str) {
            self.state().items.insert(account.into(), text.into());
        }

        fn take_reads(&self) -> Vec<String> {
            std::mem::take(&mut self.state().reads)
        }

        fn fail(&self, call: &str, after: usize) {
            self.state().fail = Some((call.into(), after));
        }

        /// Leaves the question for this item open until `release`.
        fn hold(&self, account: &str) {
            self.state().hold = Some(account.into());
        }

        /// Until someone was asked for this item.
        fn wait_for_question(&self, account: &str) {
            let asked = happens(|| self.state().reads.iter().any(|read| read == account));
            if !asked {
                self.release();
            }
            assert!(asked, "no question for {account}");
        }

        fn release(&self) {
            self.state().hold = None;
            self.changed.notify_all();
        }
    }

    impl State {
        fn call(&mut self, name: &str, account: &str) -> Result<(), SecretError> {
            match &mut self.fail {
                Some((call, after)) if *call == format!("{name} {account}") => {
                    if *after == 0 {
                        return Err(refused());
                    }
                    *after -= 1;
                    Ok(())
                }
                _ => Ok(()),
            }
        }
    }

    impl KeychainItems for Fake {
        fn exists(&self, account: &str) -> Result<bool, SecretError> {
            let mut state = self.state();
            state.call("exists", account)?;
            Ok(state.items.contains_key(account))
        }

        fn read(&self, account: &str) -> Result<Option<String>, SecretError> {
            let mut state = self.state();
            state.call("read", account)?;
            // As it was when the question came.
            let Some(text) = state.items.get(account).cloned() else {
                return Ok(None);
            };
            state.reads.push(account.into());
            let held = |state: &mut State| state.hold.as_deref() == Some(account);
            let state = self.changed.wait_while(state, held).unwrap();
            if state.refuse {
                return Err(refused());
            }
            Ok(Some(text))
        }

        fn write(&self, account: &str, text: &str) -> Result<(), SecretError> {
            let mut state = self.state();
            state.call("write", account)?;
            state.items.insert(account.into(), text.into());
            Ok(())
        }

        fn remove(&self, account: &str) -> Result<(), SecretError> {
            let mut state = self.state();
            state.call("remove", account)?;
            state.items.remove(account);
            Ok(())
        }
    }

    struct Setup {
        dir: TempDir,
        keychain: Arc<Fake>,
    }

    impl Setup {
        fn new() -> Self {
            Self {
                dir: TempDir::new(),
                keychain: Arc::default(),
            }
        }

        /// With these passwords saved by an earlier run.
        fn with(passwords: &[(ConnId, &str)]) -> Self {
            let setup = Self::new();
            let store = setup.start();
            for (id, password) in passwords {
                store.set(*id, password).unwrap();
            }
            setup.keychain.take_reads();
            setup
        }

        fn path(&self) -> PathBuf {
            self.dir.path().join("passwords.json")
        }

        /// A Datadam that starts now, and knows no key yet.
        fn start(&self) -> EncryptedStore {
            EncryptedStore::at(Some(self.path()), self.keychain.clone())
        }

        fn file(&self) -> serde_json::Value {
            serde_json::from_slice(&self.bytes()).unwrap()
        }

        fn bytes(&self) -> Vec<u8> {
            std::fs::read(self.path()).unwrap()
        }

        fn set_aside(&self) -> Option<Vec<u8>> {
            std::fs::read(self.dir.path().join("passwords-unreadable.json")).ok()
        }

        fn key(&self) -> String {
            self.keychain.item(KEY_ACCOUNT).unwrap()
        }
    }

    fn some(password: &str) -> Result<Option<String>, SecretError> {
        Ok(Some(password.into()))
    }

    const LOST: Result<Option<String>, SecretError> = Err(SecretError::Lost);

    /// Whether it happened within a reasonable time.
    fn happens(done: impl Fn() -> bool) -> bool {
        let start = Instant::now();
        while !done() {
            if start.elapsed() > Duration::from_secs(20) {
                return false;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        true
    }

    /// Reads `ids` at the same time, and calls `answer` when they all wait for
    /// the same question.
    fn read_together(
        store: &EncryptedStore,
        ids: std::ops::Range<ConnId>,
        answer: impl FnOnce(),
    ) -> Vec<Result<Option<String>, SecretError>> {
        std::thread::scope(|scope| {
            let threads: Vec<_> = ids.map(|id| scope.spawn(move || store.get(id))).collect();
            let shared = happens(|| {
                let state = lock(&store.key);
                // One more for the state itself.
                state.question.as_ref().map(Arc::strong_count) == Some(threads.len() + 1)
            });
            // Also when it fails, or the threads would wait forever.
            answer();
            assert!(shared, "not one shared question");
            threads.into_iter().map(|t| t.join().unwrap()).collect()
        })
    }

    #[test]
    fn saves_and_reads_back() {
        let setup = Setup::new();
        let store = setup.start();
        assert_eq!(store.get(1), Ok(None));
        store.set(1, "one").unwrap();
        store.set(2, "two").unwrap();
        store.set(1, "new").unwrap();
        for store in [store, setup.start()] {
            assert_eq!(store.get(1), some("new"));
            assert_eq!(store.get(2), some("two"));
            assert_eq!(store.get(3), Ok(None));
        }
        assert_eq!(setup.file()["incomplete"], false);
        setup.start().delete(1).unwrap();
        assert_eq!(setup.start().get(1), Ok(None));
        assert_eq!(setup.start().get(2), some("two"));
        assert_eq!(setup.keychain.state().items.len(), 1, "only the key");
    }

    #[test]
    fn without_a_folder_there_is_no_store() {
        let keychain = Arc::new(Fake::default());
        keychain.put("connection-1", "old");
        let store = EncryptedStore::at(None, keychain.clone());
        let unavailable = |e| matches!(e, SecretError::Unavailable(_));
        assert!(store.get(1).is_err_and(unavailable));
        assert!(store.set(1, "x").is_err_and(unavailable));
        assert!(store.delete(1).is_err_and(unavailable));
        assert_eq!(keychain.item("connection-1").as_deref(), Some("old"));
    }

    #[test]
    fn the_key_is_read_once_in_a_run() {
        let setup = Setup::with(&[(1, "one"), (2, "two")]);
        let store = setup.start();
        store.get(1).unwrap();
        store.get(2).unwrap();
        store.set(3, "three").unwrap();
        store.get(3).unwrap();
        assert_eq!(setup.keychain.take_reads(), [KEY_ACCOUNT]);
    }

    #[test]
    fn starting_reads_nothing() {
        let setup = Setup::with(&[(1, "one")]);
        let store = setup.start();
        assert_eq!(setup.keychain.take_reads(), [""; 0]);
        // Nor does a connection without a password.
        assert_eq!(store.get(2), Ok(None));
        assert_eq!(setup.keychain.take_reads(), [""; 0]);
    }

    #[test]
    fn parallel_reads_ask_once() {
        let setup = Setup::with(&[(1, "p"), (2, "p"), (3, "p"), (4, "p")]);
        for id in 5..9 {
            setup.start().set(id, "p").unwrap();
        }
        setup.keychain.take_reads();
        setup.keychain.hold(KEY_ACCOUNT);
        let store = setup.start();
        let answers = read_together(&store, 1..9, || setup.keychain.release());
        assert_eq!(answers, vec![some("p"); 8]);
        assert_eq!(setup.keychain.take_reads(), [KEY_ACCOUNT]);
    }

    #[test]
    fn a_refusal_is_shared_and_the_next_try_asks_again() {
        let setup = Setup::with(&[(1, "p"), (2, "p"), (3, "p")]);
        setup.keychain.hold(KEY_ACCOUNT);
        setup.keychain.state().refuse = true;
        let store = setup.start();
        let answers = read_together(&store, 1..4, || setup.keychain.release());
        assert_eq!(answers, vec![Err(refused()); 3]);
        assert_eq!(setup.keychain.take_reads(), [KEY_ACCOUNT]);
        setup.keychain.state().refuse = false;
        assert_eq!(store.get(1), some("p"));
        assert_eq!(setup.keychain.take_reads(), [KEY_ACCOUNT]);
    }

    #[test]
    fn a_refusal_never_makes_a_key() {
        let setup = Setup::with(&[(1, "one")]);
        let (key, file) = (setup.key(), setup.bytes());
        setup.keychain.state().refuse = true;
        assert_eq!(setup.start().set(2, "two"), Err(refused()));
        assert_eq!(setup.start().get(1), Err(refused()));
        assert_eq!((setup.key(), setup.bytes()), (key.clone(), file));
        assert_eq!(setup.set_aside(), None);
        // Nor when the file is gone or damaged.
        std::fs::write(setup.path(), "{ broken").unwrap();
        assert_eq!(setup.start().set(2, "two"), Err(refused()));
        assert_eq!(setup.bytes(), b"{ broken");
        std::fs::remove_file(setup.path()).unwrap();
        assert_eq!(setup.start().set(2, "two"), Err(refused()));
        assert!(!setup.path().exists());
        assert_eq!(setup.key(), key);
    }

    #[test]
    fn an_old_item_moves() {
        let setup = Setup::new();
        setup.keychain.put("connection-1", "one");
        setup.keychain.put("connection-2", "two");
        assert_eq!(setup.start().get(1), some("one"));
        assert_eq!(setup.keychain.item("connection-1"), None);
        assert!(setup.keychain.item("connection-2").is_some(), "one by one");
        setup.keychain.take_reads();
        assert_eq!(setup.start().get(1), some("one"));
        assert_eq!(setup.keychain.take_reads(), [KEY_ACCOUNT]);
        assert_eq!(setup.file()["incomplete"], false);
    }

    #[test]
    fn a_move_that_stops_halfway_keeps_the_password() {
        let in_the_way = |setup: &Setup| setup.dir.path().join("passwords.json.tmp");
        for (call, after) in [
            ("read passwords-key", 0),
            ("write passwords-key", 0),
            ("read passwords-key", 1),
            ("file", 0),
            ("remove connection-1", 0),
        ] {
            let setup = Setup::new();
            setup.keychain.put("connection-1", "one");
            setup.keychain.fail(call, after);
            if call == "file" {
                std::fs::create_dir(in_the_way(&setup)).unwrap();
            }
            for _ in 0..2 {
                assert_eq!(setup.start().get(1), some("one"), "{call}");
                let old = setup.keychain.item("connection-1");
                assert_eq!(old.as_deref(), Some("one"), "{call}");
                setup.keychain.fail(call, 0);
            }
            // And then it goes well.
            setup.keychain.state().fail = None;
            let _ = std::fs::remove_dir(in_the_way(&setup));
            assert_eq!(setup.start().get(1), some("one"), "{call}");
            assert_eq!(setup.keychain.item("connection-1"), None, "{call}");
            assert_eq!(setup.start().get(1), some("one"), "{call}");
        }
    }

    #[test]
    fn an_old_item_that_can_not_be_read_is_not_none() {
        let setup = Setup::with(&[(1, "one")]);
        setup.keychain.put("connection-1", "newer");
        setup.keychain.fail("read connection-1", 0);
        assert_eq!(setup.start().get(1), Err(refused()));
        assert_eq!(setup.keychain.item("connection-1").unwrap(), "newer");
    }

    #[test]
    fn an_old_item_wins_over_the_file() {
        let setup = Setup::with(&[(1, "one")]);
        // Version 0.3.0 saved this.
        setup.keychain.put("connection-1", "newer");
        assert_eq!(setup.start().get(1), some("newer"));
        assert_eq!(setup.keychain.item("connection-1"), None);
        assert_eq!(setup.start().get(1), some("newer"));
    }

    #[test]
    fn a_save_replaces_the_old_item_without_reading_it() {
        let setup = Setup::new();
        setup.keychain.put("connection-1", "old");
        setup.start().set(1, "new").unwrap();
        assert_eq!(setup.keychain.item("connection-1"), None);
        assert_eq!(setup.start().get(1), some("new"));
        let reads = setup.keychain.take_reads();
        assert!(reads.iter().all(|read| read == KEY_ACCOUNT));
    }

    #[test]
    fn a_save_whose_old_item_stays_is_an_error() {
        let setup = Setup::new();
        setup.keychain.put("connection-1", "old");
        setup.keychain.fail("remove connection-1", 0);
        assert_eq!(setup.start().set(1, "new"), Err(refused()));
        assert_eq!(setup.start().delete(1), Err(refused()));
    }

    #[test]
    fn a_lost_file_is_lost_not_empty() {
        let setup = Setup::with(&[(1, "one"), (2, "two")]);
        std::fs::remove_file(setup.path()).unwrap();
        assert_eq!(setup.start().get(1), LOST);
        setup.start().set(2, "again").unwrap();
        assert_eq!(setup.start().get(1), LOST, "after another was saved");
        assert_eq!(setup.start().get(2), some("again"));

        let setup = Setup::with(&[(1, "one"), (2, "two")]);
        let key = setup.key();
        std::fs::write(setup.path(), "{ broken").unwrap();
        assert_eq!(setup.start().get(1), LOST);
        assert_eq!(setup.set_aside(), None, "reading changes nothing");
        setup.start().set(2, "again").unwrap();
        assert_eq!(setup.set_aside().unwrap(), b"{ broken");
        assert_eq!(setup.start().get(1), LOST, "after another was saved");
        assert_eq!(setup.start().get(2), some("again"));
        assert_eq!(setup.key(), key, "the key was fine");
        // The next one replaces what was kept.
        std::fs::write(setup.path(), "broken again").unwrap();
        setup.start().set(2, "again").unwrap();
        assert_eq!(setup.set_aside().unwrap(), b"broken again");
    }

    #[test]
    fn a_lost_key_is_lost() {
        let setup = Setup::with(&[(1, "one"), (2, "two")]);
        let before = setup.bytes();
        setup.keychain.state().items.clear();
        assert_eq!(setup.start().get(1), LOST);
        assert_eq!(setup.bytes(), before);
        setup.start().set(2, "again").unwrap();
        assert_eq!(setup.set_aside().unwrap(), before);
        assert_eq!(setup.start().get(1), LOST);
        assert_eq!(setup.start().get(2), some("again"));
    }

    #[test]
    fn a_key_that_goes_during_a_run_is_not_used_for_new_passwords() {
        let setup = Setup::with(&[(1, "one")]);
        let store = setup.start();
        store.get(1).unwrap();
        setup.keychain.state().items.clear();
        setup.keychain.put("connection-2", "two");
        assert_eq!(store.get(2), some("two"));
        assert_eq!(setup.keychain.item("connection-2"), None);
        assert_eq!(setup.start().get(2), some("two"));
    }

    #[test]
    fn another_key_than_the_one_of_the_file_is_lost() {
        let setup = Setup::with(&[(1, "one"), (2, "two")]);
        let (before, key) = (setup.bytes(), Key::random().unwrap().text);
        setup.keychain.put(KEY_ACCOUNT, &key);
        assert_eq!(setup.start().get(1), LOST);
        assert_eq!(setup.keychain.take_reads(), [KEY_ACCOUNT], "one question");
        setup.start().set(2, "again").unwrap();
        assert_eq!(setup.set_aside().unwrap(), before);
        assert_eq!(setup.key(), key, "it is a good key");
        assert_eq!(setup.start().get(1), LOST);
        assert_eq!(setup.start().get(2), some("again"));
    }

    #[test]
    fn a_malformed_key_is_replaced_at_the_next_save() {
        let setup = Setup::with(&[(1, "one")]);
        setup.keychain.put(KEY_ACCOUNT, "nonsense");
        assert_eq!(setup.start().get(1), LOST);
        assert_eq!(setup.key(), "nonsense");
        setup.start().set(2, "two").unwrap();
        assert!(Key::parse(&setup.key()).is_some());
        assert_eq!(setup.start().get(1), LOST);
        assert_eq!(setup.start().get(2), some("two"));
    }

    #[test]
    fn one_bad_entry_leaves_the_key_and_the_others() {
        let setup = Setup::with(&[(1, "one"), (2, "two")]);
        let (key, mut file) = (setup.key(), setup.file());
        file["passwords"]["1"] = file["passwords"]["2"].clone();
        std::fs::write(setup.path(), file.to_string()).unwrap();
        assert_eq!(setup.start().get(1), LOST);
        assert_eq!(setup.start().get(2), some("two"));
        setup.start().set(1, "again").unwrap();
        assert_eq!(setup.start().get(1), some("again"));
        assert_eq!(setup.start().get(2), some("two"));
        assert_eq!(setup.key(), key);
        assert_eq!(setup.set_aside(), None);
        assert_eq!(setup.file()["incomplete"], false);
    }

    #[test]
    fn a_removed_password_stays_none_in_an_incomplete_file() {
        let setup = Setup::with(&[(1, "one"), (2, "two")]);
        std::fs::remove_file(setup.path()).unwrap();
        setup.start().set(2, "again").unwrap();
        assert_eq!(setup.file()["incomplete"], true);
        for id in [1, 2] {
            assert_ne!(setup.start().get(id), Ok(None));
            setup.start().delete(id).unwrap();
            assert_eq!(setup.start().get(id), Ok(None));
        }
        assert_eq!(setup.start().get(3), LOST);
    }

    #[test]
    fn removing_asks_nothing() {
        let setup = Setup::with(&[(1, "one"), (2, "two")]);
        setup.keychain.put("connection-1", "old");
        setup.keychain.state().refuse = true;
        setup.start().delete(1).unwrap();
        assert_eq!(setup.start().get(1), Ok(None));
        assert_eq!(setup.keychain.take_reads(), [""; 0]);

        let setup = Setup::new();
        setup.keychain.put("connection-1", "old");
        setup.start().delete(1).unwrap();
        assert_eq!(setup.keychain.item("connection-1"), None);
        assert!(!setup.path().exists(), "no file is made for it");
    }

    #[test]
    fn removing_from_a_damaged_file_is_reported() {
        let setup = Setup::with(&[(1, "one")]);
        setup.keychain.put("connection-1", "old");
        std::fs::write(setup.path(), "{ broken").unwrap();
        assert!(setup.start().delete(1).is_err());
        assert_eq!(setup.keychain.item("connection-1"), None);
        assert_eq!(setup.bytes(), b"{ broken");
        assert_eq!(setup.set_aside(), None);
    }

    #[test]
    fn a_removal_during_the_question_wins() {
        // A save, and a move whose question is for the old item or the key.
        for case in ["save", "old item", "key"] {
            let setup = Setup::with(&[(1, "one"), (2, "two")]);
            let store = setup.start();
            if case != "save" {
                setup.keychain.put("connection-1", "old");
            }
            let asked = match case {
                "old item" => "connection-1",
                _ => KEY_ACCOUNT,
            };
            setup.keychain.hold(asked);
            std::thread::scope(|scope| {
                let request = scope.spawn(|| match case {
                    "save" => store.set(1, "typed").map(|()| None),
                    _ => store.get(1),
                });
                setup.keychain.wait_for_question(asked);
                store.delete(1).unwrap();
                setup.keychain.release();
                let answer = request.join().unwrap();
                let expected = if case == "save" {
                    Ok(None)
                } else {
                    some("old")
                };
                assert_eq!(answer, expected, "{case}");
            });
            assert_eq!(setup.keychain.item("connection-1"), None, "{case}");
            assert_eq!(setup.start().get(1), Ok(None), "{case}");
            assert_eq!(setup.start().get(2), some("two"), "{case}");
        }
    }

    #[test]
    fn a_later_save_during_the_question_wins() {
        let setup = Setup::with(&[(1, "one")]);
        let store = setup.start();
        store.get(1).unwrap();
        setup.keychain.take_reads();
        setup.keychain.put("connection-1", "old");
        setup.keychain.hold("connection-1");
        std::thread::scope(|scope| {
            let request = scope.spawn(|| store.get(1));
            setup.keychain.wait_for_question("connection-1");
            // The key is in memory, so this one does not wait.
            store.set(1, "typed").unwrap();
            setup.keychain.release();
            assert_eq!(request.join().unwrap(), some("old"));
        });
        assert_eq!(setup.start().get(1), some("typed"));
    }

    #[test]
    fn a_save_by_another_datadam_during_the_question_wins() {
        let setup = Setup::with(&[(1, "one")]);
        let (store, other) = (setup.start(), setup.start());
        other.get(1).unwrap();
        setup.keychain.take_reads();
        setup.keychain.put("connection-1", "old");
        setup.keychain.hold("connection-1");
        std::thread::scope(|scope| {
            let request = scope.spawn(|| store.get(1));
            setup.keychain.wait_for_question("connection-1");
            other.set(1, "typed").unwrap();
            setup.keychain.release();
            assert_eq!(request.join().unwrap(), some("old"));
        });
        assert_eq!(setup.start().get(1), some("typed"));
    }

    #[test]
    fn a_newer_file_is_left_alone() {
        let setup = Setup::with(&[(1, "one")]);
        let newer = br#"{"version":2,"passwords":"elsewhere"}"#;
        std::fs::write(setup.path(), newer).unwrap();
        setup.keychain.put("connection-2", "old");
        let error = SecretError::Other("A newer Datadam wrote the saved passwords".into());
        assert_eq!(setup.start().get(1), Err(error.clone()));
        assert_eq!(setup.start().set(1, "x"), Err(error.clone()));
        assert_eq!(setup.start().delete(1), Err(error));
        assert_eq!(setup.start().get(2), some("old"));
        assert!(setup.keychain.item("connection-2").is_some());
        assert_eq!(setup.bytes(), newer);
        assert_eq!(setup.set_aside(), None);
        assert_eq!(setup.keychain.take_reads(), ["connection-2"]);
    }

    #[test]
    fn a_newer_file_that_comes_during_the_question_is_left_alone() {
        let setup = Setup::with(&[(1, "one")]);
        let store = setup.start();
        setup.keychain.hold(KEY_ACCOUNT);
        let newer = br#"{"version":2}"#;
        std::thread::scope(|scope| {
            let request = scope.spawn(|| store.set(1, "typed"));
            setup.keychain.wait_for_question(KEY_ACCOUNT);
            std::fs::write(setup.path(), newer).unwrap();
            setup.keychain.release();
            assert!(request.join().unwrap().is_err());
        });
        assert_eq!(setup.bytes(), newer);
        assert_eq!(setup.set_aside(), None);
    }

    #[test]
    fn the_check_sees_a_password_that_is_not_in_the_file() {
        let setup = Setup::with(&[(1, "one")]);
        let key = Key::parse(&setup.key()).unwrap();
        let check = |id, password| check(&setup.path(), &key, id, password);
        assert_eq!(check(1, "one"), Ok(()));
        assert!(check(1, "other").is_err());
        assert!(check(2, "one").is_err());
        std::fs::remove_file(setup.path()).unwrap();
        assert!(check(1, "one").is_err());
    }

    #[test]
    fn two_stores_on_one_file_lose_nothing() {
        let setup = Setup::new();
        for id in 0..40 {
            setup.keychain.put(&account(id), &format!("old {id}"));
        }
        // Both start without a key or a file.
        let stores = [setup.start(), setup.start()];
        std::thread::scope(|scope| {
            for (n, store) in stores.iter().enumerate() {
                for part in 0..2 {
                    scope.spawn(move || {
                        for id in (0..80).filter(|id| id % 4 == (n * 2 + part) as ConnId) {
                            if id < 40 {
                                assert_eq!(store.get(id), Ok(Some(format!("old {id}"))));
                            } else {
                                store.set(id, &format!("new {id}")).unwrap();
                            }
                        }
                    });
                }
            }
        });
        let store = setup.start();
        for id in 0..80 {
            let kind = if id < 40 { "old" } else { "new" };
            assert_eq!(store.get(id), Ok(Some(format!("{kind} {id}"))));
        }
        assert_eq!(setup.keychain.state().items.len(), 1, "only the key");
        assert_eq!(setup.set_aside(), None);
    }

    #[test]
    fn a_changed_key_is_read_again() {
        let setup = Setup::with(&[(1, "one")]);
        let stores = [setup.start(), setup.start()];
        for store in &stores {
            store.get(1).unwrap();
        }
        // Another Datadam starts a new key and a new file.
        setup.keychain.state().items.clear();
        std::fs::remove_file(setup.path()).unwrap();
        setup.start().set(1, "two").unwrap();
        let file = setup.file();
        assert_eq!(stores[0].get(1), some("two"));
        stores[1].set(2, "three").unwrap();
        assert_eq!(setup.file()["key_id"], file["key_id"]);
        assert_eq!(setup.set_aside(), None);
        assert_eq!(setup.start().get(1), some("two"));
        assert_eq!(setup.start().get(2), some("three"));
    }

    #[test]
    fn errors_do_not_hold_the_password() {
        const PASSWORD: &str = "hunter2-secret";
        let mut errors = Vec::new();
        for call in [
            "read passwords-key",
            "write passwords-key",
            "remove connection-1",
        ] {
            let setup = Setup::new();
            setup.keychain.put("connection-1", PASSWORD);
            setup.keychain.fail(call, 0);
            errors.push(setup.start().set(1, PASSWORD).unwrap_err());
        }
        let setup = Setup::with(&[(1, PASSWORD)]);
        let secrets = [PASSWORD.to_owned(), setup.key()];
        // The key and the password where they do not belong.
        std::fs::write(setup.path(), secrets.join(" ")).unwrap();
        errors.push(setup.start().get(1).unwrap_err());
        errors.push(setup.start().delete(1).unwrap_err());
        std::fs::remove_file(setup.path()).unwrap();
        std::fs::create_dir(setup.path()).unwrap();
        errors.push(setup.start().get(1).unwrap_err());
        errors.push(setup.start().set(1, PASSWORD).unwrap_err());
        for e in errors {
            for secret in &secrets {
                assert!(!format!("{e} {e:?}").contains(secret.as_str()));
            }
        }
    }
}
