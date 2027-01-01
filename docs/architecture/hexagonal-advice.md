# Advice: moving Datadam to a hexagonal architecture

Status: **implemented** in PR #2 (`1827b32`, 23 December 2026). This document
is kept as the reasoning behind the structure. It describes the code as it was
before the migration (`main` at `5b73b99`), so paths such as `src/app.rs` no
longer exist. For the current layout see the
[CONTRIBUTING.md](../../CONTRIBUTING.md#architecture); for the rules to follow see
[ARCHITECTURE.md](../../ARCHITECTURE.md).

## Summary

Move Datadam to a ports-and-adapters (hexagonal) structure in which a **core**
holds the domain types, the business rules and the traits the rules need
(ports), and everything that talks to the outside world (iced, MySQL, the
keychain, the config file, file dialogs) is an **adapter** around it.

**Recommendation: aim for a Cargo workspace with separate crates, and get
there in small steps inside the current crate first.** The compiler then
guards the boundaries, which matters once more developers work on the code,
while the app keeps working and the tests stay green after every step.

The first port already exists: `db::Connection` with its MySQL adapter. The
biggest win comes early, from splitting `src/app.rs`.

## Why

The goal is code that more developers can find their way in, where one part
can change without breaking another. Today three things get in the way:

1. **One file decides almost everything.** `src/app.rs` has 3,339 lines, four
   times the next largest file. It holds the iced `Message` enum and `update`,
   the UI state, and business rules: read-only and cautious connection modes,
   row-edit rules, the foreign-key cache and focus handling.
2. **Rules are tested through the UI.** A rule like "a read-only connection
   runs no writing statement" lives inside `App::update`'s run-query handler,
   so a test has to drive the whole iced `App` to check it.
3. **Boundaries are a habit.** `src/worker.rs` reads the keychain
   (`secrets::get`) and picks the database driver (`db::connect`) itself.
   `src/config.rs` mixes the connection model with where and how it is saved
   (`directories`, `serde`, `AppConfig::load`/`save`). Domain types such as
   `ResultSet` and `Cell` live in `db` and return `anyhow` errors.

None of this is a bug. It makes the code harder to share.

## Hexagonal, applied to Datadam

- **Domain:** plain data and pure rules. `ResultSet`, `Cell`, `ColumnMeta`,
  `ForeignKey`, `TableStructure`, `ConnectionConfig`, `ConnectionMode`, the
  SQL tokenizer and splitter (`sql.rs`), export (`export.rs`), foreign-key
  column linking (`fk.rs`).
- **Use cases:** what a user can do, as functions over domain types and
  ports: run a query (with the mode rules), open a table, edit or add or
  delete a row, follow a foreign key, test a connection, save a password.
- **Ports:** traits the use cases call. Proposed: `Database` (today's
  `db::Connection`), `Connector` (opens a `Database` from a config),
  `SecretStore` (keychain), `ConfigStore` (load/save connections).
- **Driving adapter:** the iced UI. It turns user input into use-case calls
  and shows the results.
- **Driven adapters:** MySQL/MariaDB (`mysql_async`), the OS keychain
  (`keyring`), the config file (`directories` + `serde_json`), file dialogs and
  clipboard (`rfd`, iced).

Dependencies point inward: adapters know the core; the core knows only its own
traits.

### Where today's code goes

| Today | Target |
|---|---|
| `db/mod.rs` types (`ResultSet`, `Cell`, `ColumnMeta`, …), `db/edit.rs` | core: domain |
| `db/mod.rs` `trait Connection` | core: port `Database` |
| `db/mod.rs` `connect`, `db/mysql.rs` | MySQL adapter |
| `sql.rs`, `export.rs`, `fk.rs` | core: domain (already pure, little change) |
| `config.rs` model (`ConnectionConfig`, `ConnectionMode`, `DriverKind`) | core: domain |
| `config.rs` `AppConfig::path`/`load`/`save` | infra adapter, behind `ConfigStore` |
| `secrets.rs` | infra adapter, behind `SecretStore` |
| `worker.rs` | stays in the app: it runs use cases on tokio and returns messages |
| rules in `app.rs` (modes, row edits, FK cache) | core: use cases |
| UI state in `app.rs` (tabs, focus, selection, scroll, active pane, animation) | app (iced) |
| `ui/*`, `platform.rs` | app (iced) |

## Options considered

### A. One crate, a folder per layer

`src/domain/`, `src/app/` (use cases), `src/ports/`, `src/adapters/{mysql,
keychain,config,ui}`.

- For: cheapest; mostly moving files. One `Cargo.toml`.
- Against: the boundaries are a convention. Nothing stops `use iced` inside
  `domain/`; only review catches it, and with more developers it slips in.

### B. A Cargo workspace with separate crates

A core crate without iced or MySQL in its dependencies, plus a crate per
adapter group and the app crate.

- For: the compiler guards the boundaries; core cannot see iced at all. The
  crate list is the map for new developers. Core is testable with fakes. A
  change in the UI does not rebuild core.
- Against: most work up front. Core's public API and error types need care.
  Done in one go it is a large, risky change to a working app.

### C. First A, then B

Split into layers inside one crate, split `app.rs`, then lift the stable layers
out into crates.

- For: the app works after every step; small pull requests, easy to review.
- Against: for a while the boundaries are still a habit. It takes discipline to
  finish and not stop halfway.

### Comparison

| | A · folders | B · crates | C · A, then B |
|---|---|---|---|
| Boundaries enforced by | review | compiler | review, then compiler |
| Work up front | low | high | spread over small steps |
| Risk to the working app | low | high if done at once | low |
| What a new developer sees | folders | crates in `Cargo.toml` | folders, then crates |
| Holds up with more developers | erodes | yes | yes, once finished |

**Chosen: B as the end state, reached by the path of C.** The goal is more
developers, so boundaries the compiler keeps are worth the most; a big-bang
rewrite of a working app is the main risk, so we go in steps.

## Target layout

A flat workspace with a virtual manifest, the layout rust-analyzer uses and
matklad recommends for projects of 10k to 1M lines:

```
Cargo.toml                 [workspace] members = ["crates/*"], no package
crates/
  datadam-core/            domain types, use cases, ports (traits)
  datadam-mysql/           impl Database + Connector for MySQL/MariaDB
  datadam-infra/           impl SecretStore (keyring), ConfigStore (file)
  datadam/                 iced app: main.rs, ui/, worker, wiring
docs/architecture/
```

Dependency rules:

| Crate | May depend on | Must not depend on |
|---|---|---|
| `datadam-core` | `serde` (derives only), `thiserror`, `async-trait`, `jiff` | iced, mysql_async, keyring, directories, rfd, tokio runtime |
| `datadam-mysql` | core, `mysql_async`, `tokio` | iced, infra |
| `datadam-infra` | core, `keyring`, `directories`, `serde_json` | iced, mysql |
| `datadam` | everything | — |

Shared versions go in `[workspace.dependencies]` so the crates agree.

`serde` in core is a deliberate exception: the derives on `ConnectionConfig`
describe data, not where it is stored. If the team prefers a strict core,
`datadam-infra` can keep its own file types and map them, at the cost of
duplicating the config model.

## Design decisions

### The iced boundary

`App::update` stays the only place UI state changes. A message handler:

1. reads the UI state it needs,
2. calls a use case (pure decisions directly, I/O through the worker as a
   `Task`),
3. turns the outcome into UI state or a new message.

The iced guides give the same advice: keep `update` to state changes and run
side effects as `Task`s.

Example, the run-query rule that now sits inline in `app.rs`:

```rust
// datadam-core
pub enum RunDecision {
    Run,
    Refuse { statement: String },   // read-only: nothing is sent
    Confirm { writes: Vec<String> }, // cautious: ask first
}

pub fn decide_run(mode: ConnectionMode, sql: &str) -> RunDecision { … }
```

`app.rs` keeps the UI part (start the spinner, open the confirm dialog,
show the error), and the rule gets plain unit tests without iced.

UI state that stays in the app: tabs, focus and the active pane, grid
selection and scroll, animation, dialogs. State that moves to core: connection
modes and their rules, row-edit validation, the foreign-key cache, export.

### Ports

Ports take and return domain types, never driver types. Proposed:

```rust
#[async_trait]
pub trait Database: Send + Sync {
    async fn list_databases(&self) -> Result<Vec<String>, DbError>;
    async fn execute(&self, …) -> Result<ResultSet, DbError>;
    // … today's db::Connection methods
}

#[async_trait]
pub trait Connector: Send + Sync {
    async fn connect(&self, cfg: &ConnectionConfig) -> Result<Arc<dyn Database>, DbError>;
}

pub trait SecretStore: Send + Sync {
    fn get(&self, id: ConnId) -> Result<Option<String>, SecretError>;
    fn set(&self, id: ConnId, password: &str) -> Result<(), SecretError>;
    fn delete(&self, id: ConnId) -> Result<(), SecretError>;
}

pub trait ConfigStore: Send + Sync {
    fn load(&self) -> AppConfig;
    fn save(&self, cfg: &AppConfig) -> Result<(), ConfigError>;
}
```

`main.rs` builds the adapters and hands them to the worker; the worker no
longer calls `secrets::` or `db::connect` itself.

### Async in ports: keep `async_trait`

Native `async fn` in traits (stable since Rust 1.75) does not make a trait
usable as `dyn Trait`. Datadam holds connections as `Arc<dyn Connection>`, so
`async_trait` stays for the `Database` and `Connector` ports. The Rust project
lists dyn-compatible async traits as a 2026 goal; revisit when that ships.
`SecretStore` and `ConfigStore` are synchronous today and stay so (the worker
already runs blocking calls off the UI thread).

### Errors

- Core defines typed errors with `thiserror` (`DbError`, `SecretError`,
  `ConfigError`), so the app can tell "wrong password" from "server gone".
- Adapters may use `anyhow` inside, and convert at the port.
- The app keeps `anyhow` with `.context()` where it only shows a message.

This is the usual split: typed errors for crates that others call, `anyhow`
in the application. `thiserror` is a new dependency.

### Testing

- Domain and use cases: plain unit tests in `datadam-core`, with in-memory
  fakes of the ports (a `FakeDatabase` returning fixed `ResultSet`s). Fakes
  live in a `test-support` feature or module of core, not in production code
  paths.
- Adapters: today's integration tests (`tests/mysql_integration.rs`,
  `tests/keychain.rs`) move to their adapter crates, with the same opt-in
  environment variables.
- UI: `iced_test` simulator tests (`tests/sql/keyboard_app.rs`, `rows/fk_app.rs`,
  `rows/table_info_app.rs`) stay in the app crate.

### No framework

Crates such as `hexser` offer hexagonal building blocks. We do not need them:
plain traits and modules are enough, and every developer already knows them.

## Migration plan

Each step is its own pull request; `cargo test` and `cargo clippy` are green
after each one; no behaviour changes.

1. **Domain types out of `db`.** Move `ResultSet`, `Cell`, `ColumnMeta`,
   `ForeignKey`, `RowEdit` and friends to `src/domain/`, together with `sql.rs`,
   `export.rs`, `fk.rs` and the config model. `db` re-exports for now so the
   change stays small.
   *Done when:* `src/domain/` imports nothing from iced, `mysql_async`,
   `keyring` or `directories`.
2. **Split `app.rs`.** Move the rules into use-case functions under
   `src/core/` (run-query decision, row-edit validation, FK cache, connection
   modes) with unit tests. `App::update` only maps messages to calls.
   Do this in several PRs, one feature area at a time.
   *Done when:* no business rule is reachable only through `App`.
3. **Ports for keychain and config.** Introduce `SecretStore`, `ConfigStore`
   and `Connector`; `main.rs` builds the adapters and hands them to the worker.
   *Done when:* `worker.rs` has no `use crate::secrets` and no `db::connect`.
4. **Extract `datadam-core`.** Turn the repo into a virtual-manifest workspace,
   move domain, use cases and ports into `crates/datadam-core`. Introduce the
   typed errors at this point.
   *Done when:* `datadam-core/Cargo.toml` has none of the forbidden
   dependencies, and the build fails if someone adds an iced import.
5. **Adapters into their own crates.** `datadam-mysql` and `datadam-infra`;
   the app crate wires them in `main.rs`.
   *Done when:* the app crate no longer depends on `mysql_async` or `keyring`
   directly.

Steps 1 to 3 already give most of the readability gain; steps 4 and 5 make it
stick.

## Rules for contributors

These now live in [ARCHITECTURE.md](../../ARCHITECTURE.md) as the project's
invariants, as rust-analyzer does with its architecture document:

- Core never imports iced, a database driver, the keychain or the file system.
- A port takes and returns domain types, never driver or UI types.
- A business rule lives in core and has a unit test there; the UI only calls
  it.
- `App::update` is the only place UI state changes; I/O runs as a `Task`
  through the worker.
- Adapters do not call each other; `main.rs` wires them.
- A new dependency in `datadam-core` needs agreement in review.

## Non-goals

- No rewrite and no behaviour change during the migration.
- No second database driver now; the structure only makes one possible.
- No dependency-injection container or architecture framework.
- No change to the UI's look or keyboard behaviour.

## Open questions for the team

| Question | Proposal |
|---|---|
| One infra crate, or one per adapter? | One `datadam-infra`; split when it grows. |
| `serde` derives in core, or a strict core with mapping in infra? | Allow `serde` derives in core. |
| How do errors cross the core boundary? | `thiserror` enums in core, `anyhow` in the app. |
| Keep `async_trait`, or native async traits? | Keep `async_trait` while ports are used as `dyn`. |
| Crate names | `datadam-core`, `datadam-mysql`, `datadam-infra`, `datadam`. |

## Sources

Most are blogs and guides, not a standard; rust-analyzer is the strongest
example of a large Rust workspace. No source shows an iced app with a separate
domain crate; that part is our own reasoning.

- matklad, [Large Rust Workspaces](https://matklad.github.io/2021/08/22/large-rust-workspaces.html) (2021)
- rust-analyzer, [architecture.md](https://github.com/rust-analyzer/rust-analyzer/blob/d7c99931d05e3723d878bea5dc26766791fa4e69/docs/dev/architecture.md)
- Rust blog, [Announcing `async fn` and return-position `impl Trait` in traits](https://blog.rust-lang.org/2023/12/21/async-fn-rpit-in-traits/) (2023)
- Rust project goals 2026, [dyn async traits](https://rust-lang.github.io/goals/2026/afidt-box.html)
- [async-trait](https://github.com/dtolnay/async-trait), [anyhow](https://github.com/dtolnay/anyhow)
- How To Code It, [Master hexagonal architecture in Rust](https://l-lin.github.io/programming-languages/rust/master-hexagonal-architecture-in-Rust) (mirror)
- Cogs and Levers, [Hexagonal architecture in Rust](https://tuttlem.github.io/2025/08/31/hexagonal-architecture-in-rust.html) (2025)
- iced guide, [Structuring apps](https://jl710.github.io/iced-guide/app_structure/app_structure.html)
- [hexser](https://docs.rs/crate/hexser/0.4.7)

Slides with the same comparison:
[Datadam: towards a hexagonal architecture](https://claude.ai/artifact/12mwU9uq4Kg8LL89o8Urbu).
