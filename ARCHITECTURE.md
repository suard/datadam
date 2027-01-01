# Architecture

Datadam uses ports and adapters (hexagonal) as a Cargo workspace. The crate
layout is in [CONTRIBUTING.md](CONTRIBUTING.md#architecture); why it is built this way
is in [docs/architecture/hexagonal-advice.md](docs/architecture/hexagonal-advice.md).
This file holds the rules that keep the structure intact. Read it before you
add a crate, a dependency or a new kind of I/O.

## The crates in one line each

- `datadam-core`: domain types, use cases and ports. No UI, no driver, no I/O.
- `datadam-mysql`: `Database` and `Connector` for MySQL and MariaDB.
- `datadam-postgres`: `Database` and `Connector` for PostgreSQL.
- `datadam-infra`: `SecretStore` (OS keychain, and on macOS a file of
  encrypted passwords), `ConfigStore`, `SettingsStore` and `QueryStore` (JSON files),
  `ReleaseSource` and `Installer` (updating Datadam itself), `ExportFiles`
  (exports, each in a temporary file until it is whole, and compressed when the
  name ends in `.gz`), and `LicenseFile` (the licenses in the app, which another
  program shows).
- `datadam-worker`: the worker. It owns the ports, does the app's I/O and its
  long jobs on results off the UI thread (`Request` in, `Response` out) and
  reads what the app starts with.
  `DriverConnector` is here too. No UI.
- `datadam-release`: the tool that builds and signs a release, for CI and
  developers. Never part of what users get.
- `datadam`: the iced app. It owns the UI state, asks the worker for the rest
  and wires the adapters in `main.rs`.

## Invariants

These hold everywhere. A change that breaks one needs agreement in review
first, and an update to this file.

1. **The core does no I/O and knows no framework.** `datadam-core` depends
   only on `async-trait`, `serde` (derives) and `thiserror`. No iced, database
   driver, keychain, file system or tokio. Its `Cargo.toml` enforces this:
   such an import does not compile.
2. **Dependencies point inward.** The adapters, the worker and the app depend
   on the core. The core depends on none of them, and adapters do not depend on
   each other. The app depends on the worker, which depends on the core only.
   The release tool may use `datadam-infra`, so that it writes the signed
   release file with the code that reads it. Nothing depends on the release
   tool.
3. **Ports speak domain types.** A trait in `ports.rs` takes and returns types
   from `datadam_core::domain` and errors from `datadam_core::error`, never a
   `mysql_async`, `tokio_postgres`, `keyring` or iced type.
4. **A business rule lives in a use case and has a unit test there.** If the
   answer to "may the user do this?" or "what happens next?" does not depend
   on how it looks on screen, it belongs in `datadam_core::usecase`. The app
   only turns the outcome into UI state.
5. **`App::update` is the only place UI state changes.** Message handlers live
   in `crates/datadam/src/app/`, one module per topic. I/O never runs in
   `update`: it goes to the worker and comes back as a message. The app has no
   tokio, so it can't wait for a future or start a task itself. Quitting, and
   restarting for an update, wait until the files that are being saved are on
   disk, and for exports to a file unless the user chooses "Quit anyway"
   (`app/leaving.rs`). An export that fails meanwhile gives up the quitting.
   A sort or a copy is not waited for: the jobs of the worker run on threads that
   die with the process (`on_own_thread`). Before the window opens `main.rs` calls
   `before_start`, which installs a version that waits, and `Start::load`, which
   reads what the app starts with. Both may block. `crates/datadam/clippy.toml`
   refuses the usual blocking calls in the app; an `#[allow]` or `#[expect]` there says why.
   Nor may `update` or `view` take longer for more data, SQL or text: see
   [The UI thread](#the-ui-thread).
6. **Only `main.rs` picks the adapters.** The worker receives them as
   `Arc<dyn …>` and never names a concrete adapter. The app gets a `Worker` and
   holds no port. `DriverConnector` in the worker picks a database adapter by the
   connection's `DriverKind`, but only `main.rs` fills it.
7. **Errors are typed at the core boundary.** Adapters may use `anyhow`
   inside but return an error of `datadam_core::error`, such as `DbError` or
   `UpdateError`, through a port.
8. **SQL has a dialect.** Every function that writes or reads SQL text takes a
   `Dialect`, which has no default. A place in the app that uses one has a test
   with a PostgreSQL connection that fails when the dialect is wrong.

## The UI thread

`update`, `view` and the layout of a frame run on one thread. As long as one of them is
busy the window stands still, so each gets **4 ms at most**, also with a million rows.
The limit is never raised for a case that does not meet it: that one is made faster, or
it goes in the list of known limits below, with its cause.

### What stops a mistake

| Mistake | Caught by |
|---|---|
| calling the database, the keychain or a store from the app | the compiler: the app gets none of them. Only `main.rs` may name the crates that have them: `tests/adapters.rs` |
| going through all rows, or reading all of the SQL, in `update` or `view` | the compiler: that needs an `&OffUi` |
| making an `OffUi` in the app | clippy, in `crates/datadam/clippy.toml` |
| using a file, another program, the network or a thread in the app, or waiting for something: `sleep`, a channel, `block_on`, a file dialog that blocks | clippy, in the same file |
| putting a large text in an editor at once, with `Content::with_text` | clippy, in the same file |
| using the fakes and helpers of `datadam_core::testing` in the app | `cargo check --workspace`: with `--all-targets` they are there for the tests, and so for the app too |
| a loop with `Rows::row` or `Rows::cell` | `no_message_reads_more_of_a_bigger_result`, for the messages that it sends. And an `update` through the `Window` of the tests may read 5,000 cells at most |
| leaving `Rows::widest` to the app | `rows_come_with_their_widest_values` in the worker |
| more widgets for more rows, columns, tables or lines | the tests named `…_draws_the_same_for_any_number_of_…` |
| anything else that got slow | `tests/budget.rs`, which you run by hand |

`no_message_reads_more_of_a_bigger_result` (in `tests/rows/big_data_app.rs`) does the same on 1,000
and on 100,000 rows, and wants as many cells to be read. A loop that stops before the 1,000th
row passes. Nothing tells you to add a new message there: do that when it touches rows.

A new view of something that can be long gets a test like the others.

### How it works

- **Rows.** What goes through all of them needs an `&OffUi`, which only the worker makes
  (`jobs.rs`, and `usecase/export_all.rs` in the core). Do not add a way around it. What each
  frame needs, such as the widest values, is worked out before the rows get to the app.
- **Freeing** many rows takes long too. The worker gives data a `Bin`, which frees it on
  another thread. The app uses `Worker::free`.
- **SQL that the user runs** goes to the worker first (`Request::Analyse`), which gives back a
  `Script`: the text, and what the guards need to know. Only a `Script` can be executed, so
  what runs is the text that was judged. Until it is there nothing is sent or connected.
- **The mode of a connection** can change in between. The stricter one counts: that of the
  click or that when it runs (`Decisions`). After settings that need a new session nothing
  runs (`App::settings_changed`).
- **Errors of the server** come back explained (`Failure`), as finding the mistake reads all
  of the SQL. For an error of Datadam itself there is `Failure::plain`, which reads none.
- **Text in an editor** goes in piece by piece, and only through `ui/fill.rs`. Until all of it
  is there the editor only scrolls, and its SQL does not run. Who needs the whole text takes
  it from the state (`EditHistory::text`), not from the editor.
- **The row editor** (`ui/row_editor.rs`) builds a field once it is in view. What it saves comes
  from the whole values, not from the SQL that it shows: that has long values cut short.
- **A view builds only what is in view**: `ui/in_view.rs`, and `ui/column_list.rs` for the
  Structure tab. The navigator has `ui/rows_at.rs`, as its rows fold and stay at the top. Its tree
  (`app/tree.rs`) is made for each frame, so it copies no names.
- **What every frame needs of all columns** is worked out at the end of `update` when it
  changed (`App::keep_columns`, `App::keep_peek_links`).
- **The log** has at most 500 lines of at most 2,000 characters. `ui/log.rs` wraps them.
- **The panes of an SQL tab** go through `pane_click::keep_panes`: iced would lay out all of
  them twice.
- **Text.** Words that were just shaped are kept for the next frames, in `ui/shaped_words.rs`.
  `vendor/cosmic-text` is our copy of the library that does it, with one repair: without it a
  `<` next to Hebrew text is drawn as `>`. See [vendor/README.md](vendor/README.md).

### Answers that come late

Between a question and its answer the user can close the tab, disconnect, or connect with
another server. `app/late.rs` keeps that right for all that a tab asks of a server:

- **One numbering.** `App::send` gives each such request a number (`App::next_number`), and
  notes that the tab waits for it. The answer comes back with it, as `Message::Answered`, and
  is only used when the tab still waits for that number.
- **A connection is closed at once** for the app (`App::disconnect`): its tabs wait for nothing
  any more. The worker still has to end it, and there can be a newer one by then. Nothing of
  the older one is used for that: not its rows, structure or counts, nor how its transaction ended.
- **A late change is told.** Rows that come late are never shown. A change, a commit or a
  rollback that ends late is, and only what is certain is called done or rolled back. When
  nobody knows, `maybe_edited` and `maybe_committed` have the words.
- **One way to stop.** An export has one `Stop` (`usecase/stop.rs` in the core), for closing its
  tab, disconnecting and quitting. Either it is stopped and leaves nothing, or it is finished and
  told as such. The worker then drops the query, and the adapters end it on the server.

### Adding a job

1. Add a `Request` and its `Response` to `datadam-worker`. Give it what it needs as it is
   now, in an `Arc` or a `Rows`: those are shared, not copied.
2. Do the work in `jobs.rs` with `run`. It gives an `&OffUi`, on a thread of its own, and
   an answer when the job panics.
3. For a request to a server on behalf of a tab, add it to `App::number` in `app/late.rs`.
   For other jobs put a number or a generation in the request that comes back in the answer. When it is
   there `update` compares that with what the tab shows by then, and gives an answer that is
   too late to `Worker::free`.
4. Say on screen that it is busy when it can take long, and think of what the user can do
   meanwhile: close the tab, disconnect, ask for something else, quit.
5. When its messages touch rows, add them to the steps in `tests/rows/big_data_app.rs`. When it can
   get slow, add it to `tests/budget.rs`.

### Measuring

```sh
cargo test --release -p datadam --test budget -- --ignored --nocapture
```

This prints how long each case takes, and fails when one takes longer than 4 ms: the longest
of five for an `update`, and the median of fifteen for a frame. A frame is the view, its
layout and what the widgets say, not the drawing of the pixels. Nothing else may be busy on
the computer, and a debug build says nothing.

### Known limits

These take longer than 4 ms, and are not in `tests/budget.rs`.

- iced lays out a line as a whole. So a line of 1 MB is slow in the SQL editor and in the row
  editor, and a `WHERE` or `ORDER BY` from about 8 kB on. After such a line of 1 MB each new
  text on the screen stays a little slower, as the text engine keeps its large buffers.
- The undo history copies the whole text after each edit. That shows from about 3 MB of SQL on.
- The suggestions read the whole statement, which shows when that is about 1 MB.
- The drawing of related rows builds all its blocks, also those out of view.
- A jump in a grid with long text in every cell takes longer in a larger window. It does not
  depend on how much data there is.
- A value of about 10 MB in the row editor is copied on Save.
- For a log full of Japanese the width of each character is looked up when the window gets
  another width.
- Which font has a rare sign, such as most of the Chinese ones above U+20000, is looked up in
  all fonts of the computer the first time it is shown. A screen full of new ones takes seconds.

### The form of a topic

A topic of the app is one file in `crates/datadam/src/app/`, or a folder once it has a view of its
own. `app/large_copy/` is the small example, `app/updates.rs` the larger one. A new topic has this form;
an older one gets it when there is work in it, not before.

- **Messages**: an enum of its own. `Message` has one variant for it, such as
  `LargeCopy(LargeCopyMessage)`, and `handle` one arm. What belongs to a tab has the tab in it:
  `Relations(TabId, RelationsMessage)`.
- **State**: one field in `App`, with a type of the topic. A field in that is private or
  `pub(super)`, unless a view or a test reads it.
- **Answers of the worker**: the arm in `app/responses.rs` is one call to a method in the topic.
- **View**: `view.rs` in its folder. `ui/` keeps what more topics use, such as `ui/question.rs`.
- **Imports**: `use super::*` for the types of the app. What else it needs it imports itself, so
  the shared list in `app/mod.rs` does not grow.
- **Another topic**: call its method on `App`, and do not send yourself a message for it. Reading
  its state is fine, changing its fields is not. A view may send a message of another topic.

Where the order is the rule, it stays in one place with a line for each topic: `escape`,
`modal_open`, the layers in `ui::view`, the steps after `handle` in `update`, `fail_waiting` and
`disconnected`.

What closes tabs (closing one, deleting a connection, quitting, restarting for an update) first asks,
in this order: whether to keep the saved queries of a connection that is deleted, whether to save
changed queries, and whether to roll back open transactions. Then it happens, in
`close_what_was_asked`. A cancel or a failed save ends it with nothing closed.
`app/saved_queries/leaving.rs` has this order: a new question gets its place there.

## Where does my change go?

| I want to… | Put it in |
|---|---|
| add or change a rule (modes, row edits, validation) | `datadam-core/src/usecase/`, with unit tests |
| add a field or type the whole app shares | `datadam-core/src/domain/` |
| ask the database something new | a method on `Database` in `ports.rs`, implemented in `datadam-mysql` and `datadam-postgres`, faked in `testing.rs` |
| talk to a new outside system | a new port in `ports.rs`, an adapter in `datadam-infra` (or a new crate), wired in `main.rs` |
| do I/O or other blocking work for the app | a `Request` and its `Response` in `message.rs` of `datadam-worker`, and what it does in `handle.rs`; the sessions of the tabs are in `sessions.rs` |
| sort, copy, export or compare rows, or anything else that takes longer with more rows | a job in `jobs.rs` of `datadam-worker` ([how](#adding-a-job)); what is needed in every frame is worked out when the `Rows` are made |
| change what is on screen | `crates/datadam/src/ui/`; for a list that can be long `ui/in_view.rs` |
| react to a click or key | the topic module in `crates/datadam/src/app/` ([its form](#the-form-of-a-topic)) |
| change when Datadam checks, downloads, installs or restarts for an update | `usecase/update.rs` in `datadam-core` |
| add or change a tooltip | `crates/datadam/src/ui/tip.rs`, through `App::pane_tips` or `App::dialog_tips`; never the one of iced |
| change the strip, the Help menu or the restart | `ui/updates.rs` and `app/updates.rs` in `crates/datadam/src/` |
| change how a release is found, downloaded or verified | `releases.rs` and `envelope.rs` in `datadam-infra` |
| change how the app on disk is replaced | `mac_app.rs` in `datadam-infra` |
| change the file with the licenses of others | `licenses.rs` in `datadam-release`; the texts that crates leave out are in `licenses/` |
| change what is in a release | `datadam-release`, and `.github/workflows/release.yml` |
| change when a release may go on, or starts again | `release.yml`, `macos.yml` and `no-mac.yml` in `.github/workflows/`; `tests/workflows.rs` in `datadam-release` runs their scripts |
| change how macOS asks Datadam to quit | `platform.rs` in `crates/datadam/src/`; what then happens is in `app/shell.rs` |
| change how many rows a query loads, and when more | `usecase/paging.rs` in `datadam-core` |
| change which database URLs can be pasted | `domain/database_url.rs` in `datadam-core`; reading the clipboard is `app/clipboard.rs` in `crates/datadam/src/`, because iced owns it |
| add a setting | a field with a default on `ViewSettings` in `domain/settings.rs` or `UpdateSettings` in `domain/update.rs`; an older `settings.json` lacks it |
| change how SQL is quoted, split or guarded | `domain/dialect.rs` and `domain/sql/` in `datadam-core`, for each `Dialect`: `lexer.rs` reads the tokens, `split.rs` finds the statements, `guard.rs` says what is a write or has no `WHERE`, `transactions.rs` and `changes.rs` what a statement does; `domain/script.rs` keeps the answers per statement |
| change what is refused or asked before a run | `usecase/run.rs` in `datadam-core`; when that is decided, and what can happen meanwhile, is in `app/query.rs` |
| change what happens to an answer that comes late | `app/late.rs` in `crates/datadam/src/` ([how](#answers-that-come-late)) |
| change the saved queries | what a change does, what may be saved and how one is found is `usecase/saved_queries.rs` in `datadam-core`; the file and its lock are `query_file.rs` in `datadam-infra`; the windows, the tabs and the questions are `app/saved_queries/` in `crates/datadam/src/`. Opening one never sends a request to run it |
| change what the row editor shows or saves | `ui/row_editor.rs`, and `ui/row_field.rs` for one value, in `crates/datadam/src/`; which columns are written is in `usecase/rows.rs` in `datadam-core` |
| put text in an editor, or change how an edit or undo does | `ui/fill.rs` and `app/edit_history.rs` in `crates/datadam/src/` |
| change what the SQL editor and the `WHERE` and `ORDER BY` fields suggest | `usecase/complete/` in `datadam-core`; the popup is `app/completion.rs` and `ui/completion.rs` in `crates/datadam/src/` |
| change the `WHERE` and `ORDER BY` fields of the data viewer | `app/clause.rs` and `ui/clause_input.rs` in `crates/datadam/src/` |
| change the tree of the navigator | which rows there are and how they fold is `app/tree.rs`, opening and closing by click and keeping the view and the selection in place is `app/navigator.rs`, the filter is `app/filter.rs`, and how they look is `ui/navigator.rs`, all in `crates/datadam/src/` |
| add a database driver | a new adapter crate next to `datadam-mysql`, a `DriverKind`, a `Dialect` if its SQL differs, a field in `DriverConnector` (`datadam-worker`), and an icon of our own in `assets/icons` and `ui/icon.rs` |

## Crates of others

`cargo deny check -W unmaintained` compares our crates with the known vulnerabilities, and checks
their licences and sources against `deny.toml`. `crates.yml` does it at every push, every
day and before a release.
When it fails on a vulnerability: `cargo update -p <crate>`. Is there no repaired version that fits,
then find out whether Datadam uses the part that is wrong, and add an exception with that reason and
a date to look again. When it fails on a licence or a source: look first at the crate, what its
licence asks and where it comes from, and only then change `deny.toml`. It does not see `vendor/`:
see [vendor/README.md](vendor/README.md).

## Testing

- Use cases and domain: unit tests in `datadam-core`, using the in-memory fakes
  in `testing.rs` (`test-support` feature for other crates).
- Worker: unit tests in `src/tests/` of `datadam-worker`, a file per subject, with the same fakes.
- Adapters: tests in their own crate. Those that need a database server or the real keychain are skipped
  unless their environment variables are set (see [Testing](CONTRIBUTING.md#testing)). The macOS
  keychain calls are tested on a temporary keychain. Those for updating always run, with a local server and temporary folders, and
  never use the internet. Only the one that starts an app needs
  `DATADAM_TEST_UPDATE`.
- A whole update with the real app: `update_end_to_end` in `datadam-release`, skipped unless
  `DATADAM_TEST_UPDATE` is set.
- UI: `iced_test` simulator tests in `crates/datadam/tests/`. Three programs have most of them, by
  subject: `connections`, `rows` and `sql`. A new file goes in one of those folders, with a `mod` in its
  `main.rs`; a program for each file would have to link the whole app. A file in `tests/` itself is a
  program of its own, for what a whole process shares or a server. It says why at the top. One file of a
  folder: `cargo test -p datadam --test rows copy_app::`.
- Anything at any moment in the navigator, with late answers: `tests/random_walk.rs` there. Before a
  release, or after a change in the navigator: `DATADAM_TEST_WALKS=100`, which takes about a minute.
- How long the UI thread takes: `tests/budget.rs` there, by hand ([how](#measuring)).
- On real servers: `scripts/test-servers.sh`, and `tests/server` there for how each run gets databases
  of its own. A new program with such tests goes into that script.

`macos.yml` runs the long walk and the measuring before each release, with a wider limit.

`cargo test --workspace` (or `scripts/test.sh`, which is faster), `cargo clippy --workspace --all-targets` and
`cargo check --workspace` are green before every merge. The last one builds the app as
users get it, without what is only there for the tests.
