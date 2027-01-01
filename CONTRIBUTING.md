# Contributing

For who builds, changes or releases Datadam: [building and running](#building-and-running),
[testing](#testing), [architecture](#architecture), [changes](#changes), [releasing](#releasing), and the
[fonts](#fonts) and [logo](#logo).

## Building and running

You need a current stable [Rust](https://rustup.rs) (on a Mac also Apple's command line tools:
`xcode-select --install`) and a copy of this repo. Datadam does not update a program you built this way:
get the new source and build again.

```bash
cargo run --release
```

On Linux you need the usual runtime libraries for a GUI (X11 or Wayland, plus
`libxkbcommon` and a GPU driver or Mesa).

To install it on Linux and add it to your application menu (GNOME, KDE, and launchers such as fuzzel
or rofi in `drun` mode):

```bash
cargo install --locked --path crates/datadam
./install-linux.sh
```

The script only writes a desktop entry and an icon in `~/.local/share`. Give it a path if the program
is somewhere else, and `--uninstall` to remove both files again.

## Testing

```bash
cargo test --workspace
cargo clippy --workspace --all-targets
cargo check --workspace   # as users get it: the other two also build what is only for tests
```

The tests of the release workflows need `bash` and `jq`.

GitHub runs the format check and all of these on Linux at every push (`ci.yml`); the tests that
need macOS run there before each release (`macos.yml`), except the two that are skipped without
`DATADAM_TEST_UPDATE`: a whole update (see below) and starting the app again after one.

Integration tests against real servers (skipped without `DATADAM_TEST_PORT` or, for
PostgreSQL, `DATADAM_TEST_PG_PORT`):

```bash
docker run -d --name dd-mariadb -e MARIADB_ROOT_PASSWORD=secret -p 3307:3306 mariadb:11
docker run -d --name dd-mysql   -e MYSQL_ROOT_PASSWORD=secret   -p 3308:3306 mysql:8.4
DATADAM_TEST_PORT=3307 DATADAM_TEST_PASSWORD=secret cargo test -p datadam-mysql --test mysql_integration
DATADAM_TEST_PORT=3308 DATADAM_TEST_PASSWORD=secret cargo test -p datadam-mysql --test mysql_integration
# The app itself, when the server closes the session of a tab: also on both ports.
DATADAM_TEST_PORT=3307 DATADAM_TEST_PASSWORD=secret cargo test -p datadam --test idle_session_app
# What a second run must not do, in the app: also with the two PostgreSQL variables below.
DATADAM_TEST_PORT=3307 DATADAM_TEST_PASSWORD=secret cargo test -p datadam --test run_again_app
# What the app says of a change when the connection breaks: with the same variables.
DATADAM_TEST_PORT=3307 DATADAM_TEST_PASSWORD=secret cargo test -p datadam --test unknown_outcome_app
# That the server stops too when an export is stopped: with the same variables.
DATADAM_TEST_PORT=3307 DATADAM_TEST_PASSWORD=secret cargo test -p datadam --test stop_export_app
# One test needs a second server, and a first one with a socket path that is free on your computer
# (`docker run … mysql:8.4 --socket=/tmp/dd-test-a.sock`): set DATADAM_TEST_OTHER_PORT for it too.

docker run -d --name dd-postgres -e POSTGRES_PASSWORD=secret -p 127.0.0.1:5433:5432 postgres:17
DATADAM_TEST_PG_PORT=5433 DATADAM_TEST_PG_PASSWORD=secret cargo test -p datadam-postgres --test postgres_integration
```

`DATADAM_TEST_PG_HOST`, `_USER` and `_DATABASE` are read too. The TLS test needs a server with a
self-signed certificate, and `DATADAM_TEST_PG_TLS=1`:

```bash
openssl req -x509 -newkey rsa:2048 -nodes -days 30 -subj /CN=localhost -keyout server.key -out server.crt
docker cp server.key dd-postgres:/var/lib/postgresql/data/
docker cp server.crt dd-postgres:/var/lib/postgresql/data/
docker exec dd-postgres sh -c 'cd /var/lib/postgresql/data && chown postgres server.* && chmod 600 server.key'
docker exec dd-postgres psql -U postgres -c 'ALTER SYSTEM SET ssl = on' -c 'SELECT pg_reload_conf()'
```

Round trip through the real OS keychain (writes and removes a temporary entry):

```bash
DATADAM_TEST_KEYCHAIN=1 cargo test -p datadam-infra --test keychain
```

A whole update, from 0.1.0 to 0.2.0, on a Mac with Apple Silicon. It builds Datadam twice, which
takes a minute or more. Datadam opens windows and comes to the front by itself, so do not type
meanwhile: it would end up in Datadam. The test uses a temporary home folder, app folder
and signing key, and a server on this Mac. It leaves its build of about 1.1 GB in
`target/tmp/update-end-to-end`, which makes the next run faster; you can delete that folder:

```bash
DATADAM_TEST_UPDATE=1 cargo test -p datadam-release --test update_end_to_end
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
│       │                (sql), export, foreign key links (fk), SQL text per
│       │                kind of server (dialect)
│       ├── usecase/     run (mode rules), rows (row edits), fk_cache, passwords,
│       │                row_graph (related rows and their places), transaction,
│       │                update
│       ├── ports.rs     Database, Connector, SecretStore, ConfigStore, SettingsStore,
│       │                ReleaseSource, Installer
│       ├── error.rs     DbError, SecretError, ConfigError, UpdateError
│       └── testing.rs   in-memory fakes of the ports (feature test-support)
├── datadam-worker/      owns the ports, does the app's I/O and long jobs on results off the UI thread; no UI
├── datadam-mysql/       Database + Connector for MySQL/MariaDB (mysql_async)
├── datadam-postgres/    Database + Connector for PostgreSQL (tokio-postgres)
├── datadam-infra/       SecretStore (OS keychain, and on macOS a file
│                        of encrypted passwords), ConfigStore and SettingsStore (JSON files),
│                        ReleaseSource and Installer (updating)
├── datadam-release/     makes the files of a release; never shipped
└── datadam/             the iced app
    └── src/
        ├── main.rs      picks the adapters and starts the application
        ├── app/         UI state, Message and App::update, one module per topic
        │                (grid, query, data, connections, peek, row_graph, …)
        └── ui/          layout, navigator, tabs, result grid, dialogs, styles
```

Dependencies point inward: the adapters, the worker and the app know the core;
the core knows only its own traits. `datadam-core`'s `Cargo.toml` has no iced, driver,
keychain or file-system crate, so such an import does not compile.

- **UI**: [iced](https://github.com/iced-rs/iced) (Elm architecture). The view is a pure
  function of the `App` state; every interaction becomes a `Message` that `App::update`
  handles, calling a use case for any rule. iced has no menus or context menus, so they
  are drawn as an overlay (`stack` + `pin`) at the cursor position recorded by
  `ui::widgets`.
- **Worker**: `datadam-worker` owns the ports. `Worker::run` turns a `Request` into a
  future; the app runs it as an iced `Task` on the tokio runtime and gets a `Response`
  back as `Message::Worker`, or as `Message::Answered` with a number when a tab waits for
  it: an answer that comes too late is not shown. If a connection is not open yet, `App::dispatch` connects
  first and queues the request.
- **Drivers**: everything goes through the `Database` and `Connector` ports. Adding a
  database (SQLite, …) means: a new adapter crate implementing both, a variant in
  `DriverKind`, its SQL in a `Dialect` (quoting, tokenizer, guards, transactions), and a
  connector in `DriverConnector`, filled in by `main.rs`.

### Rules for contributors

The rules, and where a change goes, are in [ARCHITECTURE.md](ARCHITECTURE.md). Read it before you add a
crate, a dependency or a new kind of I/O.

## Changes

**One subject for each pull request, and at most about 500 changed lines.** Moving code is a pull request of
its own that changes nothing else, and may be larger.

**A change that the user notices needs a file in `changes/`**: something new, something that works in another
way, or a repair. Work on tests, documents or the structure of the code needs none. Name the file after the
issue or the pull request, such as `33.md`. Use `33-export.md` for a second one, and `sort-icon.md` without a
number.

```
- Export can compress the file it saves. (by Your Name)

Some things work in another way now:

- An export to a file that is write-protected is refused. It used to replace that file.

Also better:

- All buttons have the same rounded corners.
```

Each point is one line, however long, and ends with a full stop or the name of who made it. Only these two
headings exist, and you need neither. Datadam shows the text as it is, so leave out Markdown such as
`**bold**`. `cargo test -p datadam-release` says what is wrong with a file.

## Releasing

A release is for macOS on Apple Silicon only.

Once, before the first release:

1. Make sure this repo has its final name and is public. Datadam downloads updates without logging in,
   and on most GitHub plans step 4 needs a public repo. Then check the address in `RELEASES_URL` in
   `crates/datadam-core/src/domain/update.rs`, and in [Installing on macOS](README.md#installing-on-macos).
   Installed apps keep looking at that address.
2. Make the key that signs updates, in a folder outside the repo:
   `cargo run -p datadam-release -- keygen --out <dir>`. Add the public key it prints to
   `crates/datadam-infra/update-key.pub` and commit that.
3. Store the file `datadam-update.key` in a password manager.
4. On GitHub, make an environment `release` that only tags `v*` can use, **with yourself as
   required reviewer** (leave "Prevent self-review" off, or you cannot approve your own release), and
   give it the key:
   `gh secret set DATADAM_UPDATE_KEY --env release < <dir>/datadam-update.key`. GitHub runs the
   workflow as it is in the tagged commit, so without your approval anyone who can push a tag could
   read the key. For the same reason, add a tag ruleset for `v*` that lets only you create, change
   and delete those tags.
5. Delete the file.

**Losing the key** means installed apps can never update again: everyone has to download the next
version by hand. **Leaking it** means that whoever has it, and can also publish a release here, can
install any program on the Macs of everyone who uses Datadam.

**Replacing the key** takes more than one release, because an installed app knows only the keys it was
built with, and looks only at the latest release. Add the new public key to `update-key.pub` and
keep the old one. Go on signing with the old key for at least one release, until everybody has
installed one that lists both. Only then sign with the new key, and remove the old one. Whoever
skipped those releases has to download the next version by hand once. `sign` cannot warn about this:
it knows only the current key file.

For each release:

1. Run `cargo run -p datadam-release -- prepare --version <version>` (three numbers, such as `0.2.0`). It
   moves what is in `changes/` to a section `## <version>` in `CHANGELOG.md`, by number, and sets the version
   in `Cargo.toml` and `Cargo.lock`. Read the section: you can change the order, or add a line above or below
   the points. Then run `cargo run -p datadam-release -- check --tag v<version>`, which says what is missing,
   and commit everything.
2. Merge to `main`, with the public key in it. The message of the last commit must start with
   `Prepare version `: that starts the tests on a Mac (`macos.yml`). Put the tag on that commit. You need
   not wait for the tests:

   ```bash
   git switch main && git pull
   git tag v<version> && git push origin v<version>
   ```
3. `.github/workflows/release.yml` waits until those tests have succeeded, checks that no crate has a known
   vulnerability, builds, waits for your approval, signs, and makes a draft release. Approve it on GitHub.
   Check that the draft has two files, `Datadam-<version>-macos-arm64.zip` and `datadam-macos-arm64.update`,
   and that the app in the zip opens. Then publish it as the latest release, not as a pre-release: from then
   on Datadam finds it.

**When the workflow fails**, nothing is published. If GitHub had no Mac, it starts again by itself, up to 4
attempts in all (`no-mac.yml`). If the tests on a Mac never started, and the commit is still the last one on
`main`, start them with `gh workflow run macos.yml --ref main` (with another `--ref` they do not count), and
then run the failed jobs of "Release" again. If it was a passing problem, run the failed jobs again: first
those of "macOS", then those of "Release". Otherwise fix it on `main`, delete the draft if there is one,
remove the tag with `git tag -d v<version> && git push origin --delete v<version>`, and do step 2 again.
Never reuse the tag of a release that was published.

**When a published release is bad**, publish a fixed one with a higher version. Datadam never offers an
older version, so deleting the release only stops others from getting it.

The app shows the notes from `CHANGELOG.md`, because those are signed. Editing the text of the draft
changes only the page on GitHub.

To make the files by hand, for when the workflow cannot run, you need a Mac with Apple Silicon and the key
file from your password manager. Do steps 1 and 2 first. Start without a `dist` folder: `bundle` never
replaces an app or zip that is already there. (Build the tool before you give it the key: `cargo run`
would show the key to every program that takes part in compiling.) Publish the zip and the `.update`
file from `dist`, with `notes.md` as the text, and delete the key file again.

```bash
MACOSX_DEPLOYMENT_TARGET=13.0 cargo build --release -p datadam
cargo build --locked -p datadam-release
./target/debug/datadam-release bundle --binary target/release/datadam --out dist
DATADAM_UPDATE_KEY=$(cat <dir>/datadam-update.key) ./target/debug/datadam-release sign --dist dist
```

## Fonts

The UI uses [Inter](https://rsms.me/inter/) and code uses
[JetBrains Mono](https://www.jetbrains.com/lp/mono/). Both are bundled in `assets/fonts`
(SIL Open Font License, see the license files there), so the app looks the same on every
platform. Text sizes come from one type scale in `ui/style.rs` (`style::size`).

## Logo

`assets/logo/datadam-icon.svg` is the source of the icon: a database whose lower layers hold
water, a dam for data. The PNGs and the raw 128×128 RGBA window icon are rendered from it,
e.g. `rsvg-convert -w 128 -h 128 datadam-icon.svg | magick - -depth 8 rgba:datadam-icon-128.rgba`.

The icon of the macOS app, `datadam.icns`, is made with (in `assets/logo`):

```bash
mkdir datadam.iconset
for size in 16 32 128 256 512; do
  rsvg-convert -w $size -h $size datadam-icon.svg -o datadam.iconset/icon_${size}x${size}.png
  rsvg-convert -w $((size * 2)) -h $((size * 2)) datadam-icon.svg -o datadam.iconset/icon_${size}x${size}@2x.png
done
iconutil -c icns datadam.iconset
rm -r datadam.iconset
```
