# Saved queries: plan

**Goal:** choose a saved query by name, and it opens on its own connection, ready to run.

**Spec:** [2027-01-01-saved-queries-design.md](../specs/2027-01-01-saved-queries-design.md). It is approved and decides; this
plan only divides the work and fixes the names between the parts.

**Architecture:** the rules are pure functions in core. A port `QueryStore` has one adapter, a JSON file with a lock. The worker
does all I/O and reads the SQL. The app has one new topic, `app/saved_queries/`, in the form that ARCHITECTURE.md describes.

## Global constraints

- Opening a query never runs it. No path may send `Request::Execute` or `Analyse` by opening.
- No I/O, no `is_write` and no splitting of SQL on the UI thread. Every `update` and frame under 4 ms with 1,000 queries and 1 MB of text.
- No new crates. Locking is `std::fs::File::lock`/`try_lock`.
- Texts in the app, code and docs in English, in the style of what is there. No SQL text in the log.
- An existing test changes only where the spec changes the behaviour; name each in the report.

## Names between the parts

Core, `domain/saved_query.rs`:

```rust
pub type QueryId = u64;
pub struct SavedQuery {
    pub id: QueryId, pub name: String,
    pub conn: ConnId, pub conn_name: String, pub driver: DriverKind, pub conn_deleted: bool,
    pub database: Option<String>, pub sql: String,
    pub change: u64,   // goes up with each change of name, text, connection or database
    pub opened: u64,   // higher is later; a count, not a clock
}
pub struct QueryHome { pub conn: ConnId, pub conn_name: String, pub driver: DriverKind, pub database: Option<String> }
pub enum QueryChange {
    Add { name: String, home: QueryHome, sql: String, replace: Option<QueryId> },
    /// `seen`: the `change` this tab knows; `None` replaces whatever is there. `home`: `None` leaves it as it is.
    Update { id: QueryId, seen: Option<u64>, sql: String, home: Option<QueryHome> },
    Rename { id: QueryId, name: String }, Delete { id: QueryId }, Opened { id: QueryId },
    ConnectionDeleted { conn: ConnId, name: String, keep: bool },
}
pub enum QueryRefused { BadName, NameTaken(QueryId), ChangedElsewhere, Gone }
pub enum NotSavable { Empty, TooLarge, Writes { statement: String } }
```

Core, `usecase/saved_queries.rs`:

```rust
pub fn apply(queries: &mut Vec<SavedQuery>, change: QueryChange) -> Result<Option<SavedQuery>, QueryRefused>;
pub fn may_save(sql: &str, dialects: &[Dialect]) -> Result<(), NotSavable>;   // must read in each of them
pub fn find(queries: &[SavedQuery], names: impl Fn(&SavedQuery) -> &str, typed: &str) -> Vec<usize>; // last opened first
```

Core, `ports.rs` (and `queries: Arc<dyn QueryStore>` in `Ports`, `MemoryQueries` in `testing.rs` that can fail or be changed from outside):

```rust
pub trait QueryStore: Send + Sync {
    fn list(&self) -> Result<Vec<SavedQuery>, String>;
    fn change(&self, change: QueryChange) -> Result<QueryChanged, QueryError>;
}
pub struct QueryChanged { pub query: Option<SavedQuery>, pub set_aside: Option<String> }
pub enum QueryError { Refused(QueryRefused), Failed(String) }
```

Worker: `Request::ListQueries { number }`, `Request::CheckQuery { number, sql: Arc<String>, dialects: Vec<Dialect> }` and
`Request::ChangeQuery { number, change: QueryChange, check: Vec<Dialect> }`, with the answers `Response::Queries { number, result: Result<Arc<Vec<SavedQuery>>, String> }`,
`QueryChecked { number, result: Result<(), NotSavable> }` and `QueryChanged { number, result: Result<QueryChanged, ChangeFailed> }`, where
`ChangeFailed` is `NotSavable(NotSavable)` or `Store(QueryError)`. `check` is empty for what has no SQL.

App, `app/saved_queries/mod.rs`: `SqlTab::saved: Option<SavedIn>` with `pub struct SavedIn { id, name, conn, change, text, database }`;
`SqlTab::has_unsaved_query() -> bool`; `App::save_query(tab, as_new: bool, then: AfterSave)` with `enum AfterSave { Stay, Close(PendingDiscard) }`.

## Review focus

1. Two saves at once, from two windows or one tab pressed twice: nothing is lost, and the second knows of the first.
2. An answer that comes late: the tab was closed, its text changed during the save (still a dot), the window was closed.
3. The saved file is damaged, the disk is full, the folder cannot be written: the text is still in the tab, and nothing closes.
4. `Enter` on a query whose connection asks for a password, fails, is deleted or unknown, or speaks another dialect.
5. Quitting, restarting for an update and deleting a connection with several changed tabs, open transactions and exports at the same time.

## Tasks

### Part a (dev-1): core, file, worker, then the questions when closing

**1. The contract.** All types above, `apply`, `may_save`, `find`, the port, the fake, and the requests and answers wired in the worker. Commit
at once when it compiles with its tests, so that part b can build on it: write `CONTRACT <sha>` in the report.
Tests in core: each rule of the spec about names, replacing, `seen`, `Gone`, a deleted connection (keep and not), the order, each word of a search;
`may_save` with `SHOW`, `EXPLAIN`, `UPDATE`, `SET`, `INTO OUTFILE`, `nextval` in both dialects, two statements where the second writes, only a comment, 1 MB and one byte more.
A new id is one that the list does not have: `new_id()` can give the same twice.

**2. The file.** `datadam-infra/src/query_file.rs`: `FileQueryStore::{system, at}`, `queries.json` with a version number, mode 0600, and a lock on `queries.lock`
around read, `apply` and write. A lock that stays taken for 5 seconds is an error with a plain sentence. A file with a higher version number, or one that is damaged, is never
written over: `list` gives an error, and a change sets it aside first and says where. `Opened` alone never sets a file aside. Tests: two stores on one file with many changes from
two threads lose nothing; a write that fails leaves the old file; damaged; newer version; permissions; after a restart.

**3. Closing (after b has committed its tab state; work on top of it).** The question of the spec for closing a tab, quitting, restarting and deleting a connection, before the one about transactions.
One chain for all: queries, then transactions, then it happens. *Cancel* anywhere stops it all. `app/saved_queries/leaving.rs`, with the order noted in
ARCHITECTURE.md. Deleting a connection asks *Keep* or *Delete too*. Tests in `tests/connections/quit_app.rs` and a new `tests/sql/saved_query_closing_app.rs`: each row of
the spec under "The tab", and review focus 2, 3 and 5.

**4.** `budget.rs`: opening, typing in and moving through the search window with 1,000 queries; typing in a saved tab with 1 MB of text.

### Part b (dev-2): what you see

**5. Saving.** The topic, `Cmd/Ctrl+S` and `Cmd/Ctrl+Shift+S` (also while the editor has the focus), the entries in the SQL menu, the window for the name, the question for a name that is taken or a query that was changed elsewhere, the
name and the dot in the tab. Commit the tab state early and write `TAB STATE <sha>` in the report. Work against the contract above until `CONTRACT <sha>` is there, then merge it.

**6. The search window.** `Cmd/Ctrl+O` and the menu; list, first lines, keys, double click, rename, delete, as in the spec. Long names and 800x500 fit. An empty list says how to save a first query.

**7. Opening.** As in the spec: an empty tab of the same connection is used, a tab that has the query on that connection is shown, otherwise a new tab; connecting, asking for the password, a missing database, *Open on another connection*, a deleted or unknown connection, another dialect.

**8.** `docs/features.md`, `docs/limitations.md` (not encrypted; two windows and `connections.json`), `changes/39.md`, ARCHITECTURE.md.

Tests in `tests/sql/saved_queries_app.rs`: every sentence of the spec under "Saving" and "Finding and opening", one that no request to run is ever sent by opening, and review focus 1, 2 and 4.

### Done

All tests, clippy and fmt on the joined head; `scripts/test-servers.sh` once. Then both reviewers and QA.
