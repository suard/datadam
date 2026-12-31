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
   refuses the usual blocking calls in the app; an `#[allow]` there says why.
   Nor does `update` or `view` go through all rows of a result: there can be a
   million. What does, such as `Rows::iter`, `Rows::sorted` and `export`, needs an
   `&OffUi`, so in `update` and `view` it does not compile. `off_ui` makes one:
   for the jobs of the worker (`jobs.rs`), which also read SQL and explain errors, and for each part of an export of all
   rows (`usecase/export_all.rs` in the core, which the worker runs).
   `clippy.toml` refuses `off_ui` in the app. Do not add a way around it, nor a
   loop with `Rows::row` over all rows. Freeing many rows takes long too, and the
   last one to use them is often the app. So the worker gives rows and the names
   of a database a `Bin` (`free_on`) before they leave it: that sends the data to
   a thread that frees it.
   `Worker::free` does the same for the app, which uses it for a closed tab and for an
   editor that another one replaces.
   Large text goes into an editor in pieces, and only through `ui/fill.rs`:
   `clippy.toml` refuses `Content::with_text`. A new editor gets a few kB until it was
   laid out, since iced lays out all of it the first time. The rest follows with
   `Message::GoOnFilling`, which names the text it is for. While a `Fill` is there the editor only scrolls, and its SQL
   does not run. Whoever needs the whole text then takes it from the state
   (`EditHistory::text`, or the structure for the DDL), not from the editor. An edit
   that would move many lines starts from an empty editor (`EditHistory::takes_long`).
   SQL above `COLOURED` bytes has no colours. A paste of more than that in a `WHERE` or
   `ORDER BY` field goes to the worker to be put on one line (`Request::OneLine`); until it
   is back the field can't be edited or run.
   The fields of the row editor share those limits (`Room`). A field gets its editor once
   it is in view (`RowEditor::built`), and stays there while text goes in, since that needs
   its layout. Large values go in at the start, a few at a time, also those out of view,
   and Save waits for them. What it writes comes from the whole fields (`RowEditor::edit`):
   for one that nobody edited that is the value as it was loaded. The SQL that it shows has
   long values cut short, so the `RowEdit` for that never leaves `make_preview`.
   The answer with a row has the number of the dialog that asked: by then another one can be open.
   Nor does `update` split or judge the SQL that the user runs: a script can be
   megabytes long. Run sends the text to the worker (`Request::Analyse`), which
   picks what runs and gives back a `Script`: the text, and per statement what the
   guards need to know. `Script::analyse` and `decide_run` need an `&OffUi`. Until
   the answer is there nothing is sent or connected. It has a decision for each
   mode (`Decisions`), and the stricter mode counts: the one of the click or the
   one when it runs. When the connection gets settings that need a new session
   meanwhile, nothing runs and the user is told (`App::settings_changed`): the SQL
   was meant for what they saw. Only a `Script` can be executed, so what runs is
   the text that was judged. Reading is linear in the length of the text.
   What a run gave comes back summed up (`Results`: which result to show, how many
   rows, and whether more rows go on from those that were there), so `update`
   does not work that out. A run that the server refused comes back explained (a
   `Failure` with the lines of SQL to draw): finding the mistake splits all of the
   SQL, so `Failure::new` needs an `&OffUi`. An error that Datadam says itself
   has no place in the SQL: `Failure::plain` reads none of it, and the app may
   make one. Of a text of the server the error view draws at most 4,000 characters.
   A view builds only what is in view, with a little around it: a frame costs the same
   for any number of rows, columns, tables and log lines. `ui/in_view.rs` puts each item
   in its own place in the whole list. It also keeps the state of a widget, such as the
   mouse over it, with its own item: iced goes by the position among the others, which
   changes while scrolling. What every frame needs to know of all columns (`Columns`,
   the links) is worked out at the end of `update` when it changed, and kept
   (`App::keep_columns`). `App::navigator_runs` gives the lines of the navigator without
   copying a name: what is drawn, where a line is and where an arrow goes all come from
   it. A line of the log is at most 2,000 characters (`App::log`). `ui/log.rs` wraps the
   lines itself, since it has to know how high all of them are.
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

## Where does my change go?

| I want to… | Put it in |
|---|---|
| add or change a rule (modes, row edits, validation) | `datadam-core/src/usecase/`, with unit tests |
| add a field or type the whole app shares | `datadam-core/src/domain/` |
| ask the database something new | a method on `Database` in `ports.rs`, implemented in `datadam-mysql` and `datadam-postgres`, faked in `testing.rs` |
| talk to a new outside system | a new port in `ports.rs`, an adapter in `datadam-infra` (or a new crate), wired in `main.rs` |
| do I/O or other blocking work for the app | a `Request` and its `Response` in `datadam-worker` |
| sort, copy, export or compare rows, or anything else that takes longer with more rows | a job in `jobs.rs` of `datadam-worker`; what is needed in every frame is worked out when the `Rows` are made |
| change what is on screen | `crates/datadam/src/ui/` |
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

`cargo test --workspace` and `cargo clippy --workspace --all-targets` are
green before every merge.
