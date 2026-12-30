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
    /// The item as it is now. Asks nothing. `None` only when there certainly is
    /// no such item.
    fn find(&self, account: &str) -> Result<Option<Arc<dyn KeychainItem>>, SecretError>;
    /// Makes the item, in place of one that is there. Asks nothing, unless the
    /// keychain is locked.
    fn write(&self, account: &str, text: &str) -> Result<(), SecretError>;
    /// Asks nothing; a missing item is fine. An item that is still there
    /// afterwards is an error.
    fn remove(&self, account: &str) -> Result<(), SecretError>;

    /// Asks nothing.
    fn exists(&self, account: &str) -> Result<bool, SecretError> {
        Ok(self.find(account)?.is_some())
    }
}

/// One item, as it was found. When another program changes it or makes it
/// again, this does not become the new one. Do not keep it longer than needed:
/// until it is dropped, macOS may not show this program the new item.
pub trait KeychainItem: Send + Sync {
    /// May ask.
    fn read(&self) -> Result<String, SecretError>;
    /// Whether it is still there, unchanged. Asks nothing.
    fn is_current(&self) -> Result<bool, SecretError>;
    /// Removes it if it is still there, unchanged. Asks nothing.
    fn remove(&self) -> Result<(), SecretError>;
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

/// What the keychain said, and the item that said it.
#[derive(Clone)]
struct Answer {
    found: Found,
    /// `None` when there is no item, or when the key comes from memory.
    item: Option<Arc<dyn KeychainItem>>,
}

type Question = OnceLock<Result<Answer, SecretError>>;

/// An item with its text, or `None` when there is no such item.
type ReadItem = Option<(String, Arc<dyn KeychainItem>)>;

/// How often something may change under our hands before we give up.
const TRIES: usize = 4;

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
    fn find_key(&self, fits: impl Fn(&Key) -> bool) -> Result<Answer, SecretError> {
        let question = {
            let mut state = lock(&self.key);
            if let Some(key) = state.known.as_ref().filter(|key| fits(key)) {
                return Ok(Answer {
                    found: Found::Key(key.clone()),
                    item: None,
                });
            }
            state.question.get_or_insert_default().clone()
        };
        let answer = question.get_or_init(|| {
            let Some((text, item)) = self.read_item(KEY_ACCOUNT)? else {
                return Ok(Answer {
                    found: Found::Nothing,
                    item: None,
                });
            };
            let found = Key::parse(&text).map_or(Found::Malformed, |key| Found::Key(Arc::new(key)));
            Ok(Answer {
                found,
                item: Some(item),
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
            match answer.as_ref().map(|answer| &answer.found) {
                Ok(Found::Key(key)) => state.known = Some(key.clone()),
                Ok(Found::Nothing | Found::Malformed) => state.known = None,
                Err(_) => {}
            }
        }
        answer.clone()
    }

    /// Reads an item. When it is replaced during the question, reads the new one.
    fn read_item(&self, account: &str) -> Result<ReadItem, SecretError> {
        let mut tries = 1;
        loop {
            let Some(item) = self.items.find(account)? else {
                return Ok(None);
            };
            match item.read() {
                Ok(text) => return Ok(Some((text, item))),
                Err(_) if tries < TRIES && !item.is_current()? => tries += 1,
                Err(e) => return Err(e),
            }
        }
    }

    /// Makes a key and checks that the keychain has it. Only for when there
    /// certainly is no usable one: a new key makes the old passwords useless.
    fn make_key(&self) -> Result<Arc<Key>, SecretError> {
        let key = Arc::new(Key::random()?);
        self.items.write(KEY_ACCOUNT, &key.text)?;
        let kept = self.read_item(KEY_ACCOUNT)?;
        if kept.is_none_or(|(text, _)| text != key.text) {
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
            if let Found::Key(key) = self.find_key(|key| key.id == file.key_id)?.found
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

    /// The key for a save, or why there is none.
    fn key_for_saving(&self) -> Result<Answer, SecretError> {
        // Before a question that would be for nothing.
        if password_file::read(self.path()?)? == Contents::Newer {
            return Err(newer());
        }
        self.find_key(|_| true)
    }

    /// Writes the password to the file, checks it, and removes the old item.
    /// Not a newer one that version 0.3.0 made since: that one wins. Does
    /// nothing when a later request changed the password.
    fn save(&self, save: Save, mut answer: Answer) -> Result<(), SecretError> {
        let Save { id, old, .. } = save;
        let path = self.path()?;
        let mut tries = 1;
        loop {
            let locked = password_file::lock(path)?;
            if self.overtaken(id, save.number) {
                return Ok(());
            }
            if let (true, Some(old)) = (save.moving, old)
                && !old.is_current()?
            {
                // What was read is outdated.
                return Ok(());
            }
            let contents = password_file::read(path)?;
            if contents == Contents::Newer {
                return Err(newer());
            }
            let fits = matches!((&answer.found, &contents),
                (Found::Key(key), Contents::Usable(file)) if key.id == file.key_id);
            // An answer can be outdated: another Datadam may have made a key
            // during the question. A key from memory is only good for the file
            // that has it; a new file needs the key that is in the keychain now.
            let certain = match &answer {
                Answer {
                    item: None,
                    found: Found::Key(_),
                } => fits && self.items.exists(KEY_ACCOUNT)?,
                Answer { item: None, .. } => !self.items.exists(KEY_ACCOUNT)?,
                Answer {
                    item: Some(item), ..
                } => item.is_current()?,
            };
            if !certain {
                // The lock is not held during a question.
                drop(locked);
                if tries == TRIES {
                    return Err(SecretError::Other(
                        "The key in the keychain keeps changing".into(),
                    ));
                }
                tries += 1;
                // Until the old item is dropped, a new one may not be found.
                drop(answer);
                answer = self.find_key(|_| false)?;
                continue;
            }
            let key = match &answer.found {
                Found::Key(key) => key.clone(),
                Found::Nothing | Found::Malformed => self.make_key()?,
            };
            let mut file = match contents {
                Contents::Usable(file) if fits => file,
                // A key without a file had one before.
                Contents::Missing => {
                    PasswordFile::new(&key.id, !matches!(answer.found, Found::Nothing))
                }
                _ => {
                    password_file::set_aside(path)?;
                    PasswordFile::new(&key.id, true)
                }
            };
            file.passwords
                .insert(id, Some(key.seal(id, save.password)?));
            file.write(path)?;
            check(path, &key, id, save.password)?;
            // Under the lock, so that no other Datadam still moves it.
            return old.map_or(Ok(()), |old| old.remove());
        }
    }
}

/// A password that goes to the file.
#[derive(Clone, Copy)]
struct Save<'a> {
    id: ConnId,
    password: &'a str,
    number: u64,
    /// The item to remove: the one that was there when the request started.
    old: Option<&'a dyn KeychainItem>,
    /// Whether the password comes from `old`.
    moving: bool,
}

impl SecretStore for EncryptedStore {
    fn get(&self, id: ConnId) -> Result<Option<String>, SecretError> {
        let path = self.path()?;
        let number = self.start(id, false);
        let old = account(id);
        // An old item beside an entry means that someone went back to 0.3.0
        // and saved a newer password there.
        if self.items.exists(&old)? {
            // The question for the key comes first. The other way around, the
            // old item could change while that one is open.
            let answer = self.key_for_saving();
            if let Some((password, item)) = self.read_item(&old)? {
                let save = Save {
                    id,
                    password: &password,
                    number,
                    old: Some(&*item),
                    moving: true,
                };
                if let Err(e) = answer.and_then(|answer| self.save(save, answer)) {
                    eprintln!("Saved password {id} stays in its own keychain item for now: {e}");
                }
                return Ok(Some(password));
            }
        }
        self.read_entry(path, id)
    }

    fn set(&self, id: ConnId, password: &str) -> Result<(), SecretError> {
        self.path()?;
        let number = self.start(id, true);
        let old = self.items.find(&account(id))?;
        let save = Save {
            id,
            password,
            number,
            old: old.as_deref(),
            moving: false,
        };
        self.save(save, self.key_for_saving()?)
    }

    /// Never needs the key, so it never asks.
    fn delete(&self, id: ConnId) -> Result<(), SecretError> {
        let path = self.path()?;
        self.start(id, true);
        let locked = password_file::lock(path);
        // The entry first: the old item can be newer, so stopping halfway leaves
        // the newest password, not an older one.
        let entry = locked.as_ref().map_err(SecretError::clone);
        let entry = entry.and_then(|_| remove_entry(path, id));
        let old = self.items.remove(&account(id));
        entry.and(old)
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
    #[derive(Clone, Default)]
    struct Fake(Arc<Shared>);

    #[derive(Default)]
    struct Shared {
        state: Mutex<State>,
        changed: Condvar,
    }

    #[derive(Default)]
    struct State {
        /// The texts, each with a number of its own.
        items: HashMap<String, (u64, String)>,
        made: u64,
        /// The accounts that were looked up, in order.
        finds: Vec<String>,
        /// The accounts that were read, in order.
        reads: Vec<String>,
        refuse: bool,
        /// The program is killed after it removed an item.
        die_after_remove: bool,
        /// The account whose question stays open.
        hold: Option<String>,
        /// Someone else replaces this item, or removes it, just before it is
        /// read.
        change_at_read: Option<(String, Option<String>)>,
        /// The call that fails, e.g. `read passwords-key`.
        fail: Option<String>,
    }

    /// An item as it was found, by its number.
    struct FakeItem {
        keychain: Fake,
        account: String,
        number: u64,
    }

    fn refused() -> SecretError {
        SecretError::Other("User interaction is not allowed".into())
    }

    impl Fake {
        fn state(&self) -> MutexGuard<'_, State> {
            lock(&self.0.state)
        }

        fn item(&self, account: &str) -> Option<String> {
            self.state().items.get(account).map(|item| item.1.clone())
        }

        fn put(&self, account: &str, text: &str) {
            self.state().put(account, text);
        }

        fn take_reads(&self) -> Vec<String> {
            std::mem::take(&mut self.state().reads)
        }

        fn fail(&self, call: &str) {
            self.state().fail = Some(call.into());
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
            self.0.changed.notify_all();
        }
    }

    impl State {
        fn put(&mut self, account: &str, text: &str) {
            self.made += 1;
            self.items.insert(account.into(), (self.made, text.into()));
        }

        fn remove(&mut self, account: &str) {
            self.items.remove(account);
            assert!(!self.die_after_remove, "killed");
        }

        fn call(&self, name: &str, account: &str) -> Result<(), SecretError> {
            if self.fail.as_deref() == Some(&format!("{name} {account}")) {
                return Err(refused());
            }
            Ok(())
        }
    }

    impl KeychainItems for Fake {
        fn find(&self, account: &str) -> Result<Option<Arc<dyn KeychainItem>>, SecretError> {
            let mut state = self.state();
            state.call("find", account)?;
            state.finds.push(account.into());
            let Some((number, _)) = state.items.get(account) else {
                return Ok(None);
            };
            Ok(Some(Arc::new(FakeItem {
                keychain: self.clone(),
                account: account.into(),
                number: *number,
            })))
        }

        fn write(&self, account: &str, text: &str) -> Result<(), SecretError> {
            let mut state = self.state();
            state.call("write", account)?;
            state.put(account, text);
            Ok(())
        }

        fn remove(&self, account: &str) -> Result<(), SecretError> {
            let mut state = self.state();
            state.call("remove", account)?;
            state.remove(account);
            Ok(())
        }
    }

    impl FakeItem {
        fn is_in(&self, state: &State) -> bool {
            let item = state.items.get(&self.account);
            item.is_some_and(|(number, _)| *number == self.number)
        }
    }

    impl KeychainItem for FakeItem {
        fn read(&self) -> Result<String, SecretError> {
            let mut state = self.keychain.state();
            state.call("read", &self.account)?;
            if let Some((account, text)) = state.change_at_read.take_if(|c| c.0 == self.account) {
                state.items.remove(&account);
                if let Some(text) = text {
                    state.put(&account, &text);
                }
            }
            if !self.is_in(&state) {
                return Err(refused());
            }
            // As it was when the question came.
            let text = state.items[&self.account].1.clone();
            state.reads.push(self.account.clone());
            let held = |state: &mut State| state.hold.as_ref() == Some(&self.account);
            let state = self.keychain.0.changed.wait_while(state, held).unwrap();
            if state.refuse {
                return Err(refused());
            }
            Ok(text)
        }

        fn is_current(&self) -> Result<bool, SecretError> {
            Ok(self.is_in(&self.keychain.state()))
        }

        fn remove(&self) -> Result<(), SecretError> {
            let mut state = self.keychain.state();
            state.call("remove", &self.account)?;
            if self.is_in(&state) {
                state.remove(&self.account);
            }
            Ok(())
        }
    }

    struct Setup {
        dir: TempDir,
        keychain: Fake,
    }

    impl Setup {
        fn new() -> Self {
            Self {
                dir: TempDir::new(),
                keychain: Fake::default(),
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
            EncryptedStore::at(Some(self.path()), Arc::new(self.keychain.clone()))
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
        let keychain = Fake::default();
        keychain.put("connection-1", "old");
        let store = EncryptedStore::at(None, Arc::new(keychain.clone()));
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
        // There is no key yet, so reading it is the check of the new one.
        for call in [
            "write passwords-key",
            "read passwords-key",
            "file",
            "remove connection-1",
        ] {
            let setup = Setup::new();
            setup.keychain.put("connection-1", "one");
            setup.keychain.fail(call);
            if call == "file" {
                std::fs::create_dir(in_the_way(&setup)).unwrap();
            }
            for _ in 0..2 {
                assert_eq!(setup.start().get(1), some("one"), "{call}");
                let old = setup.keychain.item("connection-1");
                assert_eq!(old.as_deref(), Some("one"), "{call}");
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
        setup.keychain.fail("read connection-1");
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
        setup.keychain.fail("remove connection-1");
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
    fn an_empty_password_is_known_to_be_empty() {
        let setup = Setup::with(&[(1, ""), (2, "two")]);
        assert_eq!(setup.start().get(1), some(""));
        setup.start().delete(1).unwrap();
        assert_eq!(setup.start().get(1), Ok(None));

        // Also after a loss, when the file is incomplete.
        setup.start().set(1, "one").unwrap();
        std::fs::write(setup.path(), "{ broken").unwrap();
        assert_eq!(setup.start().get(1), LOST);
        setup.start().set(1, "").unwrap();
        assert_eq!(setup.file()["incomplete"], true);
        assert_eq!(setup.start().get(1), some(""));
        assert_eq!(setup.start().get(2), LOST);
        setup.start().delete(1).unwrap();
        assert_eq!(setup.start().get(1), Ok(None));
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
                // The key is asked for before the old item is read.
                let expected = match case {
                    "old item" => some("old"),
                    _ => Ok(None),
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
    fn a_newer_old_item_made_during_the_question_stays() {
        // Version 0.3.0 saves NEW while this one waits for an answer.
        for (case, asked) in [
            ("move", KEY_ACCOUNT),
            ("move", "connection-1"),
            ("save", KEY_ACCOUNT),
        ] {
            let setup = Setup::with(&[(2, "two")]);
            setup.keychain.put("connection-1", "OLD");
            setup.keychain.hold(asked);
            let store = setup.start();
            std::thread::scope(|scope| {
                let request = scope.spawn(|| match case {
                    "save" => store.set(1, "typed").map(|()| None),
                    _ => store.get(1),
                });
                setup.keychain.wait_for_question(asked);
                setup.keychain.put("connection-1", "NEW");
                setup.keychain.release();
                let answer = request.join().unwrap();
                match (case, asked) {
                    ("save", _) => assert_eq!(answer, Ok(None)),
                    // The key is asked for first, so it reads the new one.
                    (_, KEY_ACCOUNT) => assert_eq!(answer, some("NEW")),
                    _ => assert_eq!(answer, some("OLD")),
                }
            });
            assert_eq!(store.get(1), some("NEW"), "{case} {asked}");
            assert_eq!(setup.start().get(1), some("NEW"), "{case} {asked}");
            assert_eq!(setup.start().get(2), some("two"), "{case} {asked}");
        }
    }

    #[test]
    fn an_old_item_that_changes_just_before_it_is_read_is_read_again() {
        let setup = Setup::with(&[(1, "moved")]);
        for (change, expected) in [(Some("NEW"), "NEW"), (None, "moved")] {
            let file = setup.bytes();
            setup.keychain.put("connection-1", "OLD");
            setup.keychain.state().change_at_read =
                Some(("connection-1".into(), change.map(Into::into)));
            assert_eq!(setup.start().get(1), some(expected));
            assert_eq!(setup.keychain.item("connection-1"), None);
            std::fs::write(setup.path(), file).unwrap();
        }
    }

    #[test]
    fn an_old_item_made_during_a_save_stays() {
        let setup = Setup::with(&[(1, "one")]);
        setup.keychain.hold(KEY_ACCOUNT);
        let store = setup.start();
        std::thread::scope(|scope| {
            let request = scope.spawn(|| store.set(1, "typed"));
            setup.keychain.wait_for_question(KEY_ACCOUNT);
            setup.keychain.put("connection-1", "NEW");
            setup.keychain.release();
            request.join().unwrap().unwrap();
        });
        assert_eq!(setup.start().get(1), some("NEW"));
    }

    #[test]
    fn a_refused_key_does_not_keep_an_old_password_from_being_used() {
        let setup = Setup::with(&[(2, "two")]);
        setup.keychain.put("connection-1", "one");
        setup.keychain.fail("read passwords-key");
        assert_eq!(setup.start().get(1), some("one"));
        assert_eq!(setup.keychain.item("connection-1").unwrap(), "one");
        let mut reads = setup.keychain.take_reads();
        reads.retain(|read| read != KEY_ACCOUNT);
        assert_eq!(reads, ["connection-1"]);
    }

    #[test]
    fn a_removal_that_stops_halfway_leaves_no_older_password() {
        let setup = Setup::with(&[(1, "outdated")]);
        setup.keychain.put("connection-1", "newest");
        // Killed right after the old item is gone.
        setup.keychain.state().die_after_remove = true;
        let store = setup.start();
        let killed = std::thread::scope(|scope| scope.spawn(|| store.delete(1)).join());
        assert!(killed.is_err());
        setup.keychain.state().die_after_remove = false;
        assert_eq!(setup.keychain.item("connection-1"), None);
        assert_eq!(setup.start().get(1), Ok(None));
    }

    #[test]
    fn a_removal_does_both_when_one_fails() {
        let setup = Setup::with(&[(1, "outdated")]);
        setup.keychain.put("connection-1", "newest");
        setup.keychain.fail("remove connection-1");
        assert_eq!(setup.start().delete(1), Err(refused()));
        assert!(setup.file()["passwords"].get("1").is_none());
        assert_eq!(setup.keychain.item("connection-1").unwrap(), "newest");

        let setup = Setup::with(&[(1, "outdated")]);
        setup.keychain.put("connection-1", "newest");
        std::fs::create_dir(setup.dir.path().join("passwords.json.tmp")).unwrap();
        assert!(setup.start().delete(1).is_err());
        assert_eq!(setup.keychain.item("connection-1"), None);
    }

    #[test]
    fn an_outdated_answer_does_not_replace_a_good_key() {
        let setup = Setup::with(&[(1, "one")]);
        setup.keychain.put(KEY_ACCOUNT, "nonsense");
        let store = setup.start();
        // The first save asks, and hears "malformed".
        setup.keychain.hold(KEY_ACCOUNT);
        std::thread::scope(|scope| {
            let saves = [2, 3].map(|id| {
                let store = &store;
                scope.spawn(move || store.set(id, "typed"))
            });
            setup.keychain.wait_for_question(KEY_ACCOUNT);
            // Another Datadam replaces the bad key and saves password 7.
            let key = Key::random().unwrap();
            let mut file = PasswordFile::new(&key.id, true);
            file.passwords
                .insert(7, Some(key.seal(7, "seven").unwrap()));
            setup.keychain.put(KEY_ACCOUNT, &key.text);
            file.write(&setup.path()).unwrap();
            setup.keychain.release();
            for save in saves {
                save.join().unwrap().unwrap();
            }
            assert_eq!(setup.key(), key.text);
        });
        assert_eq!(setup.set_aside(), None);
        assert_eq!(setup.start().get(7), some("seven"));
        assert_eq!(setup.start().get(2), some("typed"));
        assert_eq!(setup.start().get(3), some("typed"));
    }

    #[test]
    fn a_question_that_was_already_open_does_not_settle_which_key_is_there() {
        let setup = Setup::with(&[(1, "one")]);
        setup.keychain.put(KEY_ACCOUNT, "nonsense");
        let store = setup.start();
        let good = Key::random().unwrap();
        // Another thread has a question open, on the malformed text.
        let open = Arc::<Question>::default();
        let old = store.items.find(KEY_ACCOUNT).unwrap();
        setup.keychain.put(KEY_ACCOUNT, &good.text);
        let mut file = PasswordFile::new(&good.id, true);
        file.passwords
            .insert(7, Some(good.seal(7, "seven").unwrap()));
        file.write(&setup.path()).unwrap();
        let _ = open.set(Ok(Answer {
            found: Found::Malformed,
            item: old,
        }));
        lock(&store.key).question = Some(open);
        store.set(2, "typed").unwrap();
        assert_eq!(setup.key(), good.text);
        assert_eq!(setup.start().get(7), some("seven"));
        assert_eq!(setup.start().get(2), some("typed"));
    }

    #[test]
    fn a_new_file_gets_the_key_that_is_in_the_keychain() {
        for damaged in [false, true] {
            let setup = Setup::with(&[(1, "one")]);
            let store = setup.start();
            store.get(1).unwrap();
            // Another Datadam made another key, and then the file was lost.
            setup
                .keychain
                .put(KEY_ACCOUNT, &Key::random().unwrap().text);
            if damaged {
                std::fs::write(setup.path(), "{ broken").unwrap();
            } else {
                std::fs::remove_file(setup.path()).unwrap();
            }
            store.set(2, "typed").unwrap();
            assert_eq!(setup.start().get(2), some("typed"));
            assert_eq!(setup.start().get(1), LOST);
        }
    }

    #[test]
    fn a_read_waits_for_a_datadam_that_writes_a_new_file() {
        let setup = Setup::with(&[(1, "one")]);
        let file = setup.bytes();
        let writing = password_file::lock(&setup.path()).unwrap();
        std::fs::remove_file(setup.path()).unwrap();
        setup.keychain.state().finds.clear();
        std::thread::scope(|scope| {
            let request = scope.spawn(|| setup.start().get(1));
            let looked = happens(|| {
                let state = setup.keychain.state();
                state.finds.iter().any(|find| find == KEY_ACCOUNT)
            });
            std::fs::write(setup.path(), file).unwrap();
            drop(writing);
            assert!(looked);
            assert_eq!(request.join().unwrap(), some("one"));
        });
    }

    #[test]
    fn a_file_that_changes_during_the_question_is_read_again() {
        let setup = Setup::with(&[(1, "one")]);
        let before = setup.bytes();
        // Another Datadam made a new key, and is about to write its file.
        setup.keychain.state().items.clear();
        std::fs::remove_file(setup.path()).unwrap();
        setup.start().set(1, "two").unwrap();
        let after = setup.bytes();
        std::fs::write(setup.path(), before).unwrap();
        setup.keychain.take_reads();
        setup.keychain.hold(KEY_ACCOUNT);
        let store = setup.start();
        std::thread::scope(|scope| {
            let request = scope.spawn(|| store.get(1));
            setup.keychain.wait_for_question(KEY_ACCOUNT);
            std::fs::write(setup.path(), after).unwrap();
            setup.keychain.release();
            assert_eq!(request.join().unwrap(), some("two"));
        });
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
            setup.keychain.fail(call);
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
