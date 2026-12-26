# QA: U5 PostgreSQL in the app + milestone M2

**Verdict: PASS_WITH_FINDINGS on `f739d6a`.** Nothing blocks. 2 minor findings and 3 cosmetic ones.

**M2 (the whole app with PostgreSQL): pass**, except for the real window, which a person still has to look at (list below).

- Blueprint: a08e169-dirty. Branch `factory/voeg-een-postgresql-adapter-toe/u5`, holds main `d106281`.
- Servers: PostgreSQL 17.12 with TLS (self-signed certificate), MySQL 8.4.13, MariaDB 11.8.10.
- Human-eyes items pending: 6.

## How I tested

I drove the real `App`, worker and `DriverConnector` against the real servers with simulated clicks and typing, without a window (`iced_test`). I checked data changes on the server over a second connection. I looked at a selection of the rendered screens on each server, mostly PostgreSQL.

Saved connections and passwords were in memory, or in a temporary folder for one test. The person's config, keychain, clipboard, screen, mouse and keyboard were not used.

## Checks

| Check | Result |
|---|---|
| Workspace tests | 394 passed, 0 failed |
| clippy `--workspace --all-targets -D warnings`, fmt | clean |
| `datadam-postgres` on PostgreSQL 17 with TLS | 43 passed (13 unit, 30 integration), none skipped |
| `mysql_integration` on MySQL 8.4 | 11 passed, none skipped |
| `mysql_integration` on MariaDB | 11 passed, none skipped |
| Full flow through the app, on each of the 3 servers | 0 problems |
| Harder cases through the app, 9 tests | all pass |

dev-2 reports 14/14 for MySQL and MariaDB. That includes 3 unit tests; the integration tests are the same 11.

## Acceptance boxes (TICKET-5)

| Box | Result |
|---|---|
| `DriverConnector` picks by `cfg.driver` | pass: three types connected side by side. I did not separately check "only `main.rs` names the adapters" |
| PostgreSQL in menu, dialog and welcome screen | pass, seen on screen |
| A test fails when MySQL is hard-coded at each guard call site | pass, tried myself: all 5 sites give a failing test |
| The same for "SELECT in SQL editor" and the export's `result` name | pass, tried myself |
| The two tests missing in qa-u4.md | not checked separately; the workspace tests pass |
| README and ARCHITECTURE.md | pass: driver, test commands, limits and crate are there |
| Chosen schema is used again after `RESET ALL` | pass, through the app |
| README names lock waits and composite/`regclass` keys | pass |
| README says how to connect behind PgBouncer | pass |
| Integration tests on PostgreSQL 17, MySQL and MariaDB | pass |
| Workspace tests and clippy | pass |

## Findings

### Minor

**F1. The wrong type for a server gives a misleading error.** `crates/datadam-postgres/src/error.rs:28`

- Input: a PostgreSQL connection to the port of a MySQL or MariaDB server.
- Happens: "PostgreSQL text cannot hold a NUL character (code 0)". In one run on MySQL it was "invalid message length: header length < 4".
- Should: say that the server did not answer as PostgreSQL, and to check type and port.
- Cause: every `InvalidInput` error becomes the NUL text, also when the driver could not read the server's answer while connecting.
- No data risk: the connection fails and nothing runs.
- The other way round (MySQL type, PostgreSQL server) ends after 10 s with "Timed out after 10s while connecting".

**F2. A wrong password typed in the prompt is not asked for again.** `crates/datadam/src/app/connections.rs`, `prompt_submit` and `start_connect`

- Input: a connection without a saved password; connect, type a wrong password, connect again.
- Happens: the app uses the wrong password again and fails again, without a prompt. The way out is *Edit…* and typing the password there.
- Should: ask again after a refused password.
- The same on MySQL and PostgreSQL. It looks older than this ticket, so I suggest a follow-up, not a fix in U5.

### Cosmetic

These are in shared screens, not only for PostgreSQL. Fine as follow-ups.

- **F3.** The "Commit failed" message says twice that the transaction was rolled back, and is cut off (`transactions.rs:111` adds its own sentence to the adapter's text).
- **F4.** In a read-only data tab the explanation after the "read only" badge is cut off at 1280 px wide.
- **F5.** At 800x500, a table name with a space wraps over the next navigator row, and long names are cut off.

## What I tested

On all three servers unless noted:

- **Connecting:** Test connection and Save from the dialog, wrong password, unknown database, closed port, password prompt (not on MariaDB for these errors). A PostgreSQL connection comes back from a config file, which holds no password.
- **Navigator and structure:** schemas, an empty schema, names with quotes and spaces, columns, indexes, DDL, exact count.
- **Viewer:** filter, sort up/down/off; a filter with `; DROP TABLE` is refused.
- **Row edit:** quotes, backslash, é, checkbox, a bad date, add and delete. On PostgreSQL and MySQL also NULL, date picker, enum, JSON, duplicate, and a row that is gone. On PostgreSQL also arrays.
- **Foreign key peek** and "Open table".
- **Export:** SQL INSERT, copied and run on the server, gives the same rows.
- **SQL tab:** schema choice, manual commit, Commit, Rollback, DDL (rolls back on PostgreSQL; commits with a notice on MySQL and MariaDB). On PostgreSQL also auto-commit and running one statement with dollar quotes.
- **Failed transaction:** nothing is kept, Commit says it failed, and the tab works again. On PostgreSQL, a killed session is reported as rolled back.
- **Questions:** no WHERE (also with WHERE only in a comment), Cautious mode, closing a tab or quitting with an open transaction.
- **Read only:** the app refuses writes. On PostgreSQL the server also refuses a function that writes.
- **Switching type while connecting**, with a `DELETE` waiting: MySQL to PostgreSQL, MariaDB to PostgreSQL, PostgreSQL to MySQL. The app refuses the connection, runs nothing and says why; it works again after setting the right type. With the guard switched off in my copy, all three tests fail, so they do detect it.

## Not tested

- The real window; see the list below.
- "Save…" in the export dialog: it opens a native file window. Only "Copy" was tested, and only for SQL INSERT.
- The real keychain.
- Through the app: PgBouncer (tested at adapter level in qa-u3.md), other PostgreSQL versions, and very large tables.

## What a human should look at

1. **Start the real app** (back up `connections.json` first: an older Datadam loses the list once it holds a PostgreSQL connection). Check the window, Dock icon and focus.
2. **Add a PostgreSQL connection** with the password saved, quit, start again and connect: does the keychain work?
3. **Keyboard and mouse:** Ctrl+Enter, Ctrl+Shift+Enter, Tab through the dialog, scrolling in a big table and in the row editor.
4. **Export with "Save…"**: file window, file name and contents.
5. **Looks:** light and dark, a small window (F5), and the animations while connecting and running.
6. **Wording:** are the errors in F1 and F3 clear enough for now?

## Cleanup

- Removed: my containers `dd-qa-pg17`, `dd-qa-mysql84` and `dd-qa-mariadb11`, and my clone with its build folders.
- Left: `dd-qa-postgres-gone` (stopped), from the earlier round, as instructed. I did not touch other containers.
- No commits, no pushes, and no changes in the repository except this report.
