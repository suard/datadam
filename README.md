<h1>
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/logo/datadam-logo-dark.png">
    <img alt="Datadam" src="assets/logo/datadam-logo-light.png" height="72">
  </picture>
</h1>

A lightweight database tool in Rust, inspired by DBeaver.
First version: **MySQL** and **MariaDB**.

![Screenshot](docs/screenshot.png)

## What it can do

- **Manage connections**: create, edit, test and delete them (MySQL/MariaDB, optional TLS).
- **Passwords in the system keychain**: macOS Keychain, Windows Credential Manager, or the
  Secret Service on Linux (GNOME Keyring, KWallet, KeePassXC). They are never written to the
  config file. Without a keychain (e.g. over SSH or on a bare window manager) Datadam asks for
  the password when connecting and keeps it for the session only. Plain-text passwords from
  older versions are moved to the keychain on startup. Untick "Save password" to be asked
  every time.
  They are stored in `~/.config/datadam/connections.json` (Linux; on macOS/Windows the
  default config directory).
- **Keyboard control** of the connection dialog and popup menus: Tab, Shift+Tab, Up and Down
  move between fields, Left and Right choose the type and mode, Space ticks a checkbox, Enter
  saves (or presses the focused button) and Esc closes.
- **Keyboard control of the main window**: Tab and Shift+Tab move between the navigator, the
  SQL editor and the result grid; the active pane has a coloured border (a click makes a pane
  active too). In the grid the arrow keys move the selected cell and Shift+arrow grows the
  block. In the navigator Up and Down move, Right expands, Left collapses or goes up, and
  Enter opens a table. In the SQL editor Tab indents; Esc leaves the editor.
- **Connection modes**: *Read only* refuses writing SQL (before anything is sent) and row
  edits, and runs every session as `SET SESSION TRANSACTION READ ONLY` so the server refuses
  what slips through. *Cautious* asks for confirmation, naming the connection, before SQL or
  a row edit changes data. *Normal* does neither. On every connection, an `UPDATE` or
  `DELETE` without a `WHERE` asks for confirmation first, because it hits every row of its
  table. This is a guard against mistakes, not a security boundary: for real protection give
  the database user read-only grants.
- **Database Navigator**: connection → databases → tables/views, loaded lazily when expanded.
  Right-click for context menus, double-click a table to open its data.
- **SQL editor** with syntax highlighting, a choice of default database and a row limit.
  - `Ctrl+Enter`: the selection, or else the statement under the cursor (like DBeaver)
  - `Ctrl+Shift+Enter`: the whole script; each statement gets its own result tab
  - **Transactions per tab**: every SQL tab has its own database session. In *Manual commit*
    (the default, toggle in the toolbar) the first run that changes data opens a
    transaction; the toolbar then shows *Uncommitted: N* with Commit and Rollback. Reads
    never open one, and your own `BEGIN` / `COMMIT` work across runs too. DDL such as
    `ALTER TABLE` commits the open transaction implicitly; the log says so. Closing the
    tab, disconnecting or quitting with an open transaction asks first (and rolls back).
    Row edits in the data viewer are committed right away, outside the tab's transaction.
- **Data viewer** per table with `WHERE`, `ORDER BY` and `LIMIT`.
- **Edit, add, duplicate and delete rows** in the data viewer: double-click a row (or
  right-click → Edit row…) to open it in a form, with a NULL checkbox per nullable column and
  the SQL shown before you save. The row is fetched again in full, so long values are never
  written back truncated. Each save is one parameterized statement matched on the primary
  key; tables without a primary key, views and binary columns are read-only.
  Boolean columns (`tinyint(1)`) get a checkbox; `DATE`, `TIME`, `DATETIME` and `TIMESTAMP`
  columns get a 📅 button that opens a calendar and time picker. You can always type the
  value by hand as well.
- **Sort by clicking a column header**: ascending, descending, then off. In the data viewer
  this sets `ORDER BY` and reloads, so it holds beyond the row limit; in SQL results it sorts
  the fetched rows (numbers by value, `NULL` first).
- **Structure** per table: columns, indexes, DDL (`SHOW CREATE TABLE`) and **Info**: the
  estimated row count (with a button to count exactly), data and index size, next auto
  increment, engine, collation and dates. The data viewer shows the estimate next to the
  number of loaded rows.
- **Result grid** with virtual scrolling, NULL display, BLOB preview and copying
  (cell, row or everything as TSV).
- **Select cells like a spreadsheet**: click, drag or Shift+click a block; click a row number
  for the whole row; Cmd/Ctrl+A selects everything, Esc clears it. Cmd/Ctrl+C copies the
  selection as TSV (pastes into Excel or Numbers).
- **Export** the selection or all loaded rows as CSV, TSV, Markdown, JSON, SQL `INSERT`
  statements or an HTML table, with a preview: copy it, or save it via the system save
  dialog. Exports use the rows as loaded (up to the row limit; long values are cut at
  10,000 characters).
- **Follow foreign keys**: values of a foreign key column get a `↗`. Click it (or
  Cmd/Ctrl+click the cell, or use the cell menu) to see the row it refers to in a small
  window; follow keys in that row further, go back with `←`, or open the table filtered
  on that row. Foreign keys are read per database from `information_schema` the first
  time they are needed; Refresh reloads them.
- The server is recognized on connect (`VERSION()`), so you get a notice
  when a "MySQL" connection is actually a MariaDB server (or the other way round).
- Light and dark theme, or follow the system (View menu).
- **Visible progress everywhere**: connection status dots, spinners and progress lines while
  connecting, loading or running a query (with elapsed time), toasts when work finishes or
  fails, flashes and shakes on new results and errors, and a pulsing dot on background tabs
  with new results. Turn the animations off under View → Animations.

## Fonts

The UI uses [Inter](https://rsms.me/inter/) and code uses
[JetBrains Mono](https://www.jetbrains.com/lp/mono/). Both are bundled in `assets/fonts`
(SIL Open Font License, see the license files there), so the app looks the same on every
platform. Text sizes come from one type scale in `ui/style.rs` (`style::size`).

## Logo

`assets/logo/datadam-icon.svg` is the source of the icon: a database whose lower layers hold
water, a dam for data. The PNGs and the raw 128×128 RGBA window icon are rendered from it,
e.g. `rsvg-convert -w 128 -h 128 datadam-icon.svg | magick - -depth 8 rgba:datadam-icon-128.rgba`.

## Building and running

```bash
cargo run --release
```

On Linux you need the usual runtime libraries for a GUI (X11 or Wayland, plus
`libxkbcommon` and a GPU driver or Mesa).

## Testing

```bash
cargo test --workspace
```

Integration test against a real server (skipped without `DATADAM_TEST_PORT`):

```bash
docker run -d --name dd-mariadb -e MARIADB_ROOT_PASSWORD=secret -p 3307:3306 mariadb:11
docker run -d --name dd-mysql   -e MYSQL_ROOT_PASSWORD=secret   -p 3308:3306 mysql:8.4
DATADAM_TEST_PORT=3307 DATADAM_TEST_PASSWORD=secret cargo test -p datadam-mysql --test mysql_integration
DATADAM_TEST_PORT=3308 DATADAM_TEST_PASSWORD=secret cargo test -p datadam-mysql --test mysql_integration
```

Round trip through the real OS keychain (writes and removes a temporary entry):

```bash
DATADAM_TEST_KEYCHAIN=1 cargo test -p datadam-infra --test keychain
```

## Architecture

Ports and adapters (hexagonal), as a Cargo workspace. The core holds the domain
types, the business rules and the traits (ports) the rules need; everything
that talks to the outside world is an adapter around it. The reasoning is in
[docs/architecture/hexagonal-advice.md](docs/architecture/hexagonal-advice.md);
the rules to follow are in [ARCHITECTURE.md](ARCHITECTURE.md).

```
crates/
├── datadam-core/        no UI, no driver, no I/O
│   └── src/
│       ├── domain/      ResultSet, Cell, ConnectionConfig, …; SQL tokenizer
│       │                (sql), export, foreign key links (fk), MySQL SQL text
│       │                (dialect)
│       ├── usecase/     run (mode rules), rows (row edits), fk_cache, passwords
│       ├── ports.rs     Database, Connector, SecretStore, ConfigStore
│       ├── error.rs     DbError, SecretError, ConfigError
│       └── testing.rs   in-memory fakes of the ports (feature test-support)
├── datadam-mysql/       Database + Connector for MySQL/MariaDB (mysql_async)
├── datadam-infra/       SecretStore (OS keychain), ConfigStore (JSON file)
└── datadam/             the iced app
    └── src/
        ├── main.rs      picks the adapters and starts the application
        ├── app/         UI state, Message and App::update, one module per topic
        │                (grid, query, data, connections, peek, keys, …)
        ├── worker.rs    runs port calls as async tasks, off the UI thread
        └── ui/          layout, navigator, tabs, result grid, dialogs, styles
```

Dependencies point inward: the adapters and the app know the core; the core
knows only its own traits. `datadam-core`'s `Cargo.toml` has no iced, driver,
keychain or file-system crate, so such an import does not compile.

- **UI**: [iced](https://github.com/iced-rs/iced) (Elm architecture). The view is a pure
  function of the `App` state; every interaction becomes a `Message` that `App::update`
  handles, calling a use case for any rule. iced has no menus or context menus, so they
  are drawn as an overlay (`stack` + `pin`) at the cursor position recorded by
  `ui::widgets`.
- **Worker**: `Worker::run` turns a `Request` into a future; the app runs it as an iced
  `Task` on the tokio runtime and gets a `Response` back as `Message::Worker`. If a
  connection is not open yet, `App::dispatch` connects first and queues the request.
- **Drivers**: everything goes through the `Database` and `Connector` ports. Adding a
  database (PostgreSQL, SQLite, …) means: a new adapter crate implementing both, a
  variant in `DriverKind`, and a connector picked in `main.rs`.

### Rules for contributors

- Core never imports iced, a database driver, the keychain or the file system.
- A port takes and returns domain types, never driver or UI types.
- A business rule lives in core and has a unit test there; the UI only calls it.
- `App::update` is the only place UI state changes; I/O runs as a `Task` through the
  worker.
- Adapters do not call each other; `main.rs` wires them.
- A new dependency in `datadam-core` needs agreement in review.

## Known limitations / roadmap

- [ ] Cancelling a running query (`KILL QUERY <id>`).
- [ ] Resizable columns in the result grid.
- [ ] Import (CSV, SQL).
- [ ] SSH tunnel.
- [ ] Autocomplete in the editor (table and column names from the navigator).
- [ ] Query history, and keeping open tabs between sessions.
- [ ] More navigator nodes: routines, triggers, events, users.
- [ ] Extra drivers: PostgreSQL, SQLite.
