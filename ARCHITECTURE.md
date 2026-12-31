# Architecture

Datadam uses ports and adapters (hexagonal) as a Cargo workspace. The crate
layout is in the [README](README.md#architecture); why it is built this way
is in [docs/architecture/hexagonal-advice.md](docs/architecture/hexagonal-advice.md).
This file holds the rules that keep the structure intact. Read it before you
add a crate, a dependency or a new kind of I/O.

## The crates in one line each

- `datadam-core`: domain types, use cases and ports. No UI, no driver, no I/O.
- `datadam-mysql`: `Database` and `Connector` for MySQL and MariaDB.
- `datadam-postgres`: `Database` and `Connector` for PostgreSQL.
- `datadam-infra`: `SecretStore` (OS keychain, and on macOS a file of
  encrypted passwords), `ConfigStore` and `SettingsStore` (JSON files),
  `ReleaseSource` and `Installer` (updating Datadam itself), and `ExportFiles`
  (exports, each in a temporary file until it is whole).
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
   inside but return `DbError`, `SecretError`, `ConfigError` or `UpdateError`
   through a port.
8. **SQL has a dialect.** Every function that writes or reads SQL text takes a
   `Dialect`, which has no default. A place in the app that uses one has a test
   with a PostgreSQL connection that fails when the dialect is wrong.

## The UI thread

`update`, `view` and the layout of a frame run on one thread. As long as one of them is
busy the window stands still, so each gets **4 ms at most**, also with a million rows.
The limit is never raised for a case that does not meet it: that one is made faster, or
it goes in the list of known limits below, with its number and its cause.

### What stops a mistake

| Mistake | Caught by |
|---|---|
| calling the database, the keychain or a store from the app | the compiler: the app gets none of them. Only `main.rs` may name the crates that have them: `tests/adapters.rs` |
| going through all rows, or reading all of the SQL, in `update` or `view` | the compiler: that needs an `&OffUi` |
| making an `OffUi` in the app | clippy, `disallowed-methods` |
| using the fakes and helpers of `datadam_core::testing` in the app | `cargo check --workspace`: with `--all-targets` they are there for the tests, and so for the app too |
| `std::fs`, `File`, `Path::exists` and the like, `thread::sleep`, a thread, process or socket, waiting for a channel, a file dialog that blocks, `block_on` or `Content::with_text` in the app | clippy, in `crates/datadam/clippy.toml` |
| a loop with `Rows::row` or `Rows::cell` | `no_message_reads_more_of_a_bigger_result`, which counts the cells that are read, for the messages in its lists |
| leaving `Rows::widest` to the app | `rows_come_with_their_widest_values` in the worker |
| more widgets for more rows, columns, tables or lines | the tests named `…_draws_the_same_for_any_number_of_…` |
| anything else that got slow | `tests/budget.rs`, which you run by hand |

That counting test (`tests/big_data_app.rs`) does the same on 1,000 and on 100,000 rows, and
wants as many cells to be read. So a loop that stops before the 1,000th row passes. It does
not see what goes through rows without `Rows::row` or `Rows::cell`, or through something
else that is long. Its `in_the_lists!` names every message: a new one does not compile there
until you say that it is in the lists, or that it is not. Say there also why it does not
touch rows: the compiler does not ask for that. The test fails when one
that is said to be in the lists is not sent.

A new view of something that can be long gets a test like the others.

### How it works

- **Rows.** What goes through all of them, such as `Rows::iter`, `Rows::sorted` and
  `export`, needs an `&OffUi`. `off_ui` makes one: for the jobs of the worker (`jobs.rs`),
  which also read SQL and explain errors, and for each part of an export of all rows
  (`usecase/export_all.rs` in the core, which the worker runs). Do not add a way around it.
  What each frame needs, such as the widest values, the worker has worked out before the
  rows get to the app.
- **Freeing.** Freeing many rows takes long too, and the last one to use them is often the
  app. So the worker gives rows and the names of a database a `Bin` (`free_on`) before they
  leave it: that sends the data to a thread that frees it. `Worker::free` does the same for
  the app, which uses it for a closed tab and for an editor that another one replaces.
- **What a run gave** comes back summed up (`Results`: which result to show, how many rows,
  and whether more rows go on from those that were there). A run that the server refused
  comes back explained (a `Failure` with the lines of SQL to draw): finding the mistake
  splits all of the SQL, so `Failure::new` needs an `&OffUi`. An error that Datadam says
  itself has no place in the SQL: `Failure::plain` reads none of it, and the app may make
  one. Of a text of the server the error view draws at most 4,000 characters.
- **SQL that the user runs** can be megabytes long. Run sends the text to the worker
  (`Request::Analyse`), which picks what runs and gives back a `Script`: the text, and per
  statement what the guards need to know. `Script::analyse` and `decide_run` need an
  `&OffUi`. Until the answer is there nothing is sent or connected. It has a decision for
  each mode (`Decisions`), and the stricter mode counts: the one of the click or the one
  when it runs. When the connection gets settings that need a new session meanwhile,
  nothing runs and the user is told (`App::settings_changed`): the SQL was meant for what
  they saw. Only a `Script` can be executed, so what runs is the text that was judged.
  Reading is linear in the length of the text.
- **Text in an editor** goes in piece by piece, and only through `ui/fill.rs`. A new editor
  gets a few kB until it was laid out, since iced lays out all of it the first time. The
  rest follows with `Message::GoOnFilling`, which names the text it is for. While a `Fill`
  is there the editor only scrolls, and its SQL does not run. Whoever needs the whole text
  then takes it from the state (`EditHistory::text`, or the structure for the DDL), not from
  the editor. An edit that would move many lines starts from an empty editor
  (`EditHistory::takes_long`). SQL above `COLOURED` bytes has no colours. A paste of more
  than that in a `WHERE` or `ORDER BY` field goes to the worker to be put on one line
  (`Request::OneLine`); until it is back the field can't be edited or run.
- **The row editor** shares those limits among its fields (`Room`). A field gets its editor
  once it is in view (`RowEditor::built`), and stays there while text goes in, since that
  needs its layout. Large values go in at the start, a few at a time, also those out of
  view, and Save waits for them. What it writes comes from the whole fields
  (`RowEditor::edit`): for one that nobody edited that is the value as it was loaded. The
  SQL that it shows has long values cut short, so the `RowEdit` for that never leaves
  `make_preview`. The answer with a row has the number of the dialog that asked: by then
  another one can be open.
- **A view builds only what is in view**, with a little around it. `ui/in_view.rs` puts each
  item in its own place in the whole list. It also keeps the state of a widget, such as the
  mouse over it, with its own item: iced goes by the position among the others, which
  changes while scrolling. It knows how high its items are, or measures them
  (`in_view::measured`), and tells the app where its view starts when that is another place
  than it was made for. The columns of a table in the Structure tab are in
  `ui/column_list.rs`.
- **What every frame needs of all columns** (`Columns`, the links) is worked out at the end
  of `update` when it changed, and kept (`App::keep_columns`, `App::keep_peek_links`).
  `App::navigator_runs` gives the lines of the navigator without copying a name: what is
  drawn, where a line is and where an arrow goes all come from it.
- **The log** has at most 500 lines of at most 2,000 characters (`App::log`). `ui/log.rs`
  wraps them itself, since it has to know how high all of them are.
- **The panes of an SQL tab** go through `pane_click::keep_panes`: a new `pane_grid` of iced
  throws the widgets in it away in its second frame, and then lays out all of them again.

### Adding a job

1. Add a `Request` and its `Response` to `datadam-worker`. Give it what it needs as it is
   now, in an `Arc` or a `Rows`: those are shared, not copied.
2. Do the work in `jobs.rs` with `run`. It gives an `&OffUi`, on a thread of its own, and
   an answer when the job panics.
3. Put a number or a generation in the request that comes back in the answer. When it is
   there `update` compares that with what the tab shows by then, and gives an answer that is
   too late to `Worker::free`.
4. Say on screen that it is busy when it can take long, and think of what the user can do
   meanwhile: close the tab, disconnect, ask for something else, quit.
5. Say in `tests/big_data_app.rs` whether the message touches rows, and add it to the lists
   there when it does. Add it to `tests/budget.rs` when it can get slow.

### Measuring

```sh
cargo test --release -p datadam --test budget -- --ignored --nocapture
```

This prints how long each case takes, and fails when one takes longer than 4 ms: the longest
of five for an `update`, and the median of fifteen for a frame. A few cases that can't be
repeated are measured once, or three times. A frame is the view, its layout and what the
widgets say, not the drawing of the pixels. It takes about a minute. Nothing else may be
busy on the computer, and a debug build says nothing.

### Known limits

These are printed as "not checked". The longest of six runs on 2026-12-31 on Linux, in ms.

| Case | Takes | Because |
|---|---|---|
| one line of 1 MB in the SQL editor: a letter / Enter / undo | 470 / 520 / 480 | iced lays out a line as a whole |
| a value of 1 MB on one line: opening the row | 123 | the same |
| a `WHERE` or `ORDER BY` of 8 kB / 60 kB: a letter or a paste | 6 / 45 | the same; 4 kB takes 3.1 |
| 5 MB of SQL: a letter at the start / at the end | 5.1 / 15 | the undo history copies and compares the whole text after each edit; at the end the suggestions also read all of it |
| 5 MB of SQL: Enter / undo at the start | 5.8 / 7.4 | the undo history, and all lines below it move |
| one statement of 1 MB: a letter | 18 | the suggestions look at the whole statement |
| a paste of 64 kB at the end of 3 / 4 / 5 MB of SQL | 6.3 / 6.6 / 8.0 | the undo history; at 2 MB it takes 3.2 |
| a paste of 256 kB at the end of 2 / 3 / 5 MB of SQL | 4.0 / 5.7 / 8.2 | the same |
| a paste of 5 MB in an empty editor | 4.2 | the text is copied and compared |
| a grid with long text in every cell, 1280 / 2560 wide: a jump | 3.8 / 7.6 | each cell in view is laid out: depends on the window, not on the data |
| the row editor with a value of 10 MB: opening / Save | 3.5 / 8.6 | the list of its lines moves in memory, which took 8.3 when that memory was new; the value is copied. With 5 MB it takes 2.9 / 4.3 |
| 200 blocks of related rows: they arrive / nothing changes | 8.6 / 4.0 | all blocks are built, also those out of view |
| another width of the window, with a log full of Japanese | 7.9 | the width of each character is looked up. When all are as wide it takes 2 |

After a line of 1 MB was laid out, each text that is new on the screen takes 0.1 ms longer
until Datadam stops: the text engine keeps its large buffers. That is why the cases with one
come last in `budget.rs`.

## Where does my change go?

| I want to… | Put it in |
|---|---|
| add or change a rule (modes, row edits, validation) | `datadam-core/src/usecase/`, with unit tests |
| add a field or type the whole app shares | `datadam-core/src/domain/` |
| ask the database something new | a method on `Database` in `ports.rs`, implemented in `datadam-mysql` and `datadam-postgres`, faked in `testing.rs` |
| talk to a new outside system | a new port in `ports.rs`, an adapter in `datadam-infra` (or a new crate), wired in `main.rs` |
| do I/O or other blocking work for the app | a `Request` and its `Response` in `datadam-worker` |
| sort, copy, export or compare rows, or anything else that takes longer with more rows | a job in `jobs.rs` of `datadam-worker` ([how](#adding-a-job)); what is needed in every frame is worked out when the `Rows` are made |
| change what is on screen | `crates/datadam/src/ui/`; for a list that can be long `ui/in_view.rs` |
| react to a click or key | the topic module in `crates/datadam/src/app/` |
| change when Datadam checks, downloads, installs or restarts for an update | `usecase/update.rs` in `datadam-core` |
| change the strip, the Help menu or the restart | `ui/updates.rs` and `app/updates.rs` in `crates/datadam/src/` |
| change how a release is found, downloaded or verified | `releases.rs` and `envelope.rs` in `datadam-infra` |
| change how the app on disk is replaced | `mac_app.rs` in `datadam-infra` |
| change what is in a release | `datadam-release`, and `.github/workflows/release.yml` |
| change how macOS asks Datadam to quit | `platform.rs` in `crates/datadam/src/`; what then happens is in `app/shell.rs` |
| change how many rows a query loads, and when more | `usecase/paging.rs` in `datadam-core` |
| add a setting | a field with a default on `ViewSettings` in `domain/settings.rs` or `UpdateSettings` in `domain/update.rs`; an older `settings.json` lacks it |
| change how SQL is quoted, split or guarded | `domain/dialect.rs` and `domain/sql.rs` in `datadam-core`, for each `Dialect`; `domain/script.rs` keeps the answers per statement |
| change what is refused or asked before a run | `usecase/run.rs` in `datadam-core`; when that is decided, and what can happen meanwhile, is in `app/query.rs` |
| change what the row editor shows or saves | `ui/row_editor.rs`, and `ui/row_field.rs` for one value, in `crates/datadam/src/`; which columns are written is in `usecase/rows.rs` in `datadam-core` |
| put text in an editor, or change how an edit or undo does | `ui/fill.rs` and `app/edit_history.rs` in `crates/datadam/src/` |
| change what the SQL editor and the `WHERE` and `ORDER BY` fields suggest | `usecase/complete/` in `datadam-core`; the popup is `app/completion.rs` and `ui/completion.rs` in `crates/datadam/src/` |
| change the `WHERE` and `ORDER BY` fields of the data viewer | `app/clause.rs` and `ui/clause_input.rs` in `crates/datadam/src/` |
| add a database driver | a new adapter crate next to `datadam-mysql`, a `DriverKind`, a `Dialect` if its SQL differs, a field in `DriverConnector` (`datadam-worker`), and an icon of our own in `ui/driver_icon.rs` |

## Testing

- Use cases and domain: unit tests in `datadam-core`, using the in-memory fakes
  in `testing.rs` (`test-support` feature for other crates).
- Worker: unit tests in `datadam-worker`, with the same fakes.
- Adapters: tests in their own crate. Those that need a database server or the real keychain are skipped
  unless their environment variables are set (see the README). The macOS keychain calls are tested on a
  temporary keychain. Those for updating always run, with a local server and temporary folders, and
  never use the internet. Only the one that starts an app needs
  `DATADAM_TEST_UPDATE`.
- A whole update with the real app: `update_end_to_end` in `datadam-release`, skipped unless
  `DATADAM_TEST_UPDATE` is set.
- UI: `iced_test` simulator tests in `crates/datadam/tests/`.
- How long the UI thread takes: `tests/budget.rs` there, by hand ([how](#measuring)).

`cargo test --workspace`, `cargo clippy --workspace --all-targets` and
`cargo check --workspace` are green before every merge. The last one builds the app as
users get it, without what is only there for the tests.
