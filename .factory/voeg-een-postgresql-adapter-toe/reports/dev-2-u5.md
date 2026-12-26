# Report: dev-2, U5 PostgreSQL in the app, with docs

Factory: a08e169-dirty. Ticket: TICKET-5, `done`. Branch `factory/voeg-een-postgresql-adapter-toe/u5`,
head `f739d6a68327ca1c95d74ee7a96b98520c46fc6f`, not pushed. It contains `main` at `d106281`, with U3 and U4.

Checks, all on this head:

| Check | Result |
|---|---|
| `cargo test --workspace` (integration tests skip there) | 394/394 |
| clippy `--workspace --all-targets`, `fmt --check` | no lints, clean |
| PostgreSQL 17.12 with TLS | 43/43 |
| PostgreSQL through PgBouncer 1.26.1, session pooling, `options` ignored | 42/43, see below |
| MySQL 8.4.13 | 14/14 |
| MariaDB 11.8.10 | 14/14 |

The one failure through PgBouncer is `errors_say_what_went_wrong`: a wrong password shows as `Unreachable`.
decisions.md accepts that.

## Round 2: delta on `3dfee56`

- **S1 fixed, `5baf572`.** When a server answers in another dialect than its connection is set to, the app
  runs nothing on it, closes it and says: "Shop is set to PostgreSQL, but a MySQL server answered. Nothing was
  run; connect again." The reviewer's scenario is a test through the real worker (`type_change_app.rs`). It
  failed first: the `DELETE` reached MySQL. MySQL against MariaDB keeps its notice, also tested.
  - **Nothing stays behind.** The waiting SQL tab gets the message, its transaction state is cleared and the
    queue is emptied. Three things did stay waiting, after any failed connect: the row editor, a delete, and
    the structure of a data tab. They now hear it too.
  - **While the old connection closes** it keeps the state "connecting", so nothing is sent to it. A run in
    that moment fails with "connect again".
  - A run that was reported as failed is not sent by the next connect. That was right, but had no test.
- **N1, `842ee42`.** The DDL view has a PostgreSQL test. It compares pictures, as only colours differ there,
  with a control that nothing else in the picture does. **N2** left as it is.
- **Typed `RESET ALL`, `ef6f453`** (reviewer-2-u3 F1). The rest of the script uses the chosen schema again, also
  inside a transaction and after its rollback. The test failed first.
- **README, `0cfb1a7`.** Tried with a real PgBouncer: without `ignore_startup_parameters = options` it refuses the
  connection, and with transaction pooling 25 of 30 integration tests fail. The sentence that the server's own
  `datestyle` and so on apply was no longer true and is gone. Read-only is enforced by the server there too; the
  read-only tests pass through the pooler. The limits from qa-u3 F1 and F2 are in.
- **Mutations:** each part of S1 and the DDL dialect, taken out one at a time, makes a test fail.

For follow-up, not changed: other settings saved while connecting also apply only after reconnecting. With a
changed host, or read-only just switched on, the connection that was being made is still used. The guard in the
app does follow the new mode at once, but the server does not enforce read-only on that connection yet.

## Done

- **`DriverConnector`** (`app/connector.rs`) picks by `cfg.driver`. Only `main.rs` names the adapters.
- **PostgreSQL can be chosen** in the menu, the dialog and on the welcome screen (`new_connection_app.rs`).
- **Call sites** (`postgres_guard_app.rs`, `worker.rs`): I hard-coded MySQL at each of `decide_run`,
  `sql_to_run`, `begins_before`, `RunOutcome`, `check_table_select`, "SELECT in SQL editor" and the export
  name `result`. Each time at least one test failed.
- **qa-u4 F1 and F2** each have a test, and each test fails with the mutation from that report.
- **README and ARCHITECTURE.md**: driver, test commands with TLS, DDL that waits for Commit, and a section
  with the limits from spec 9, qa-u2 F3, U2 N3 and dev-1-u3.md.
- **The whole chain, once by throwaway test** (not committed): `Worker` with the real `DriverConnector`
  connected to MySQL, MariaDB and PostgreSQL. On PostgreSQL it also rolled back DDL, listed tables, read a
  structure, filtered with `$$a;b$$` and edited a row.

- **MySQL 8.4:** `end_to_end` failed there since before this task (`630a4d6`), because it made `email` `TEXT`
  with a unique key on it. That one line now drops the key too, in a commit of its own, as approved in
  decisions.md.

## Decisions

1. The buttons on the welcome screen wrap. Three did not fit at 800x500.
2. ARCHITECTURE.md has a new invariant 8: SQL functions take a `Dialect` without a default, and a place in
   the app that uses one has a test with PostgreSQL. This is the rule the tickets already followed.
   Accepted in decisions.md.
3. `postgres_is_not_offered_yet` in the core became `every_kind_is_offered`.

## To watch

- I did not click through the app by hand. The tests drive the UI with the iced simulator.
- An older Datadam that reads a `connections.json` with a PostgreSQL connection starts with an empty list
  and overwrites the file at the next save. The README warns about it.
