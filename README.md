<h1>
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/logo/datadam-logo-dark.png">
    <img alt="Datadam" src="assets/logo/datadam-logo-light.png" height="72">
  </picture>
</h1>

**Your databases, without the wait or the worry.**

Datadam is a small desktop app for **MySQL**, **MariaDB** and **PostgreSQL**. It shows the first rows
while the rest comes in, always tells you which database you are in, and asks before you run an
`UPDATE` or `DELETE` without a `WHERE`.

**[Download for Mac](https://github.com/suard/datadam/releases/latest)** · Apple silicon, macOS 13 or
newer · about 12 MB · [other systems](#other-systems)

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/screenshot-dark.png">
  <img alt="Datadam with the orders of a shop on a production connection, and in a small window the customer that one order refers to" src="docs/screenshot.png">
</picture>

## Why Datadam

- **You always see where you are.** The connection, the database and the server are above every tab, and
  every window that changes data names the connection.
- **It helps against mistakes.** Make production *Read only* or *Cautious*. An `UPDATE` or `DELETE` without
  a `WHERE` gets a question first on every connection, and what you change to rows in the SQL editor
  waits for your Commit, unless you choose *Auto commit*.
- **Results show at once, and grow as you scroll.** Your SQL needs no `LIMIT` for a big table:
  you get the first 1,000 rows, and more near the end. A table tab has a *Limit* of its own.
- **Suggestions know your tables.** Type `JOIN` and the tables with a foreign key to yours come first;
  after `ON` you get the whole condition.
- **Your passwords stay safe.** The system keychain protects them, and they are never readable in a file.

## Good to know first

- The ready-made download is only for Macs with Apple silicon.
- It is not signed with an Apple Developer ID, so macOS blocks it the first time you open it. The
  steps below get you past that. After an update macOS may ask for your keychain password.
- Not there yet: stopping a running query, SSH tunnels, importing data, and a history of your queries.
  See [all known limitations](docs/limitations.md).

## Installing on macOS

For Macs with Apple Silicon. Datadam needs macOS 13 or newer; only macOS 26 is tested.

1. Download `Datadam-<version>-macos-arm64.zip` from the
   [releases page](https://github.com/suard/datadam/releases) and open it.
2. Move `Datadam.app` to your **Applications** folder with Finder. From another place, such as
   Downloads, macOS may run a read-only copy that cannot update itself.
3. Open Datadam. It is not signed with an Apple Developer ID, so macOS blocks it the first time. Choose
   **Done**, not *Move to Trash*. Then go to System Settings > Privacy & Security, scroll down, choose
   **Open Anyway** and confirm with your password. That button is there for about an hour after you
   tried to open Datadam.

From then on Datadam tells you when there is a new version, and installs it when you say so. See
[Updating](docs/updating.md), also for going back to the previous version.

### Other systems

On other systems, or for an Intel Mac, [build it yourself](CONTRIBUTING.md#building-and-running). On
Linux a script adds Datadam to your application menu.

## What it can do

- **Connect**: paste a database URL to fill in a new connection, with TLS if you like.
- **Find**: filter the tables in the navigator, and sort and filter rows with `WHERE` and `ORDER BY`.
- **Write SQL**: colours, suggestions, undo, a transaction per tab, and errors marked in your SQL.
- **Edit rows** in a form that shows the SQL before you save.
- **Follow foreign keys**: click `↗` to see the row behind a value, or draw a row with all that is
  related to it.
- **Export** a selection or every row, as CSV, TSV, Markdown, JSON, SQL or HTML.
- **Look inside a table**: columns, indexes, DDL and size.
- **Work your way**: with the keyboard, and in light or dark.

[Everything it can do](docs/features.md), with the details.

## More

- [What it can do](docs/features.md), in full
- [Updating, and going back](docs/updating.md)
- [Known limitations](docs/limitations.md)
- [What is new in each version](CHANGELOG.md)
- [Building, testing and releasing](CONTRIBUTING.md), and the [architecture](ARCHITECTURE.md)
- [Questions, bugs and ideas](https://github.com/suard/datadam/issues)
- [Reporting a vulnerability](SECURITY.md), in private

Written in Rust, inspired by DBeaver.

**Licence**: not decided yet. The repository has none, so ask before you copy or change the code.
