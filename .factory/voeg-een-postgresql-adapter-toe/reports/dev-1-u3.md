# Report: dev-1, U3 PostgreSQL adapter

Factory: a08e169-dirty. Ticket: TICKET-3. Branch `factory/voeg-een-postgresql-adapter-toe/u3`,
head `358c9f0` (2 commits on `dc623a6`, not pushed).

**New head: `5bda0b9`**, one commit on `1442cc2`: the amendment to spec 5.1.

## Settings the app relies on (amendment to spec 5.1)

| Check on `5bda0b9` | Result |
|---|---|
| PostgreSQL 17, TLS on, direct | 30/30 integration and 13/13 unit tests, three runs in a row |
| The same through PgBouncer 1.26.1 | 29/30 and 13/13; only the wrong-password test fails, as accepted |
| Workspace tests without a server | 358/358 (tests that need a server skip) |
| clippy `--workspace --all-targets`, fmt | no lints, ok |

- `standard_conforming_strings`, `bytea_output` and `datestyle` are set where read-only is: after
  connecting and after every reset (a pooled connection used again, and a typed `DISCARD ALL`).
- **Added: a typed `RESET ALL`** in a tab. It does not go through our reset, and behind a pooler it
  would have switched `standard_conforming_strings` back for the rest of that tab.
- The startup options stay: on a direct connection `RESET ALL` then goes back to the right values.
- **Test:** `what_the_app_relies_on_holds_without_startup_options`, in `wire.rs` because it has to leave
  the startup options out. It needs a server, and a user that may create roles: it makes a role
  `dd_odd` with other defaults and drops it again. It failed before the fix on a direct connection.
  I also removed each of the new calls in turn, and the test failed every time.
- It checks read-only as well, so the fix in `1442cc2` is **now guarded on a direct connection too**.
- Not covered: a typed `SET` or `RESET` of one of these settings by name. That is the user's own
  choice, and spec 9 already lists it for `standard_conforming_strings`.

`main` is now at `da74c54` (U4). This branch does not have that yet; it still holds `main` at `eb8b830`.

## Earlier: `1442cc2`

Two commits on `cfee95e`. S1 of review round 2 is fixed, and so is a read-only hole behind a pooler
that I found while checking it.

## Review round 2: S1 and read-only behind a pooler

| Check on `1442cc2` | Result |
|---|---|
| Integration on PostgreSQL 17, TLS on, direct | 30/30, three runs in a row |
| The same through PgBouncer | 29/30; the wrong-password test, see below |
| Workspace tests without a server | 357/357 (integration tests skip) |
| clippy `--workspace --all-targets`, fmt | no lints, ok |

Tried with PgBouncer 1.26.1, session pooling, `ignore_startup_parameters = options`, with the whole
integration suite through it.

- **S1, `88562f4`.** Reproduced: 28 of 30 tests failed through the pooler. `datadam.chosen_schema` is no
  startup option any more; it is set once after connecting. `the_chosen_schema_is_no_startup_option`
  checks that `driver_config` does not name it.
- **Read-only, `1442cc2`: it did not hold everywhere, and now it does.**
  - Safe already: typed SQL, key lookups and row edits. They set or start read-only themselves.
  - **The hole:** `count_rows` on a view that calls a writing function. Through the pooler the count
    succeeded and the table was empty afterwards. PgBouncer passes `default_transaction_read_only` on,
    but with a `SET`, so our `RESET ALL` when a pooled connection is used again went back to writing.
  - **The fix:** read-only is also set after connecting and after every reset.
  - **Proof:** the count is now in `read_only_survives_a_statement_that_switches_it_off`. Through the
    pooler it failed before and passes now. The same for a pooler that drops every option, which I
    imitated by leaving all startup options out for one run. Against a direct connection that test
    passed before as well, so at this head only a run through a pooler guards this fix.
- **Left as it was at this head** (since then the first is accepted, the second fixed in `5bda0b9`):
  - A wrong password through PgBouncer shows as `Unreachable`, not `AccessDenied`: PgBouncer sends a
    code of class 08, and spec 5.4 maps that to `Unreachable`. The message does say "password
    authentication failed". This is the one integration test that fails through the pooler.
  - `bytea_output` is ignored by the pooler, so the server's own setting applies. With the default,
    `hex`, nothing changes; with `escape`, binary values show as text. Setting it after connecting
    and after each reset would solve that.

## Earlier: `cfee95e`

Three commits on `13cf5a4`. B1, N1 and N2 of review round 1 are fixed.

## Review round 1 (`reviewer-2-u3.md`)

| Check on `cfee95e` | Result |
|---|---|
| Integration on PostgreSQL 17, TLS on | 30/30, three runs in a row |
| Workspace tests without a server | 356/356 (integration tests skip) |
| clippy `--workspace --all-targets`, fmt | no lints, ok |

- **B1, `cfee95e`.** A run without a schema goes back to the server's own path. The test failed first,
  with the reviewer's result. **This differs from the suggestion:** the mark is not in the client but
  on the server, in a setting of our own next to the path (`datadam.chosen_schema`, then declared at
  startup; see S1 above). Path and mark then commit and roll back together, savepoints included.
  Tested in `without_a_chosen_schema_the_servers_own_path_applies`: a rollback after the reset (between
  runs, within a script, to a savepoint), a failed transaction, `SET LOCAL` followed by a commit, the
  user's own `SET search_path` (before, during and after a chosen schema), and the pool.
- **What the user sees:** a path set by hand stays when the tab goes to a chosen schema only inside a
  transaction that is rolled back. Otherwise the chosen schema replaces it, and "none" after that gives
  the server's path, not the one set by hand.
- **Cost:** a run without a schema asks the server one extra thing first. It uses only `SHOW`, `SET` and
  `RESET`, so a `SET TRANSACTION ISOLATION LEVEL` after it still works; the isolation test covers that now.
- **N1, `012dfe4`.** `a_server_that_refuses_tls_is_not_spoken_to_in_plain_text`: a local listener turns
  TLS down and must receive nothing more, strict and with "accept invalid". With `Prefer` it fails: the
  listener then gets the startup message with the user name. Needs no PostgreSQL.
- **N2, `8b55c76`.** The comment on `begin` now says that the guard refuses `SET TRANSACTION READ WRITE`.
- The read-only code did not change, apart from that comment.

## Earlier: `13cf5a4`

**`13cf5a4`** has `main` at `eb8b830` (U2) merged in. Every check passes, and all boxes of
the ticket are ticked.

| Check on `13cf5a4` | Result |
|---|---|
| Workspace tests without a server | 354/354 (integration tests skip) |
| clippy `--workspace --all-targets`, fmt | no lints, ok |
| Integration on PostgreSQL 17, TLS on | 29/29, three runs in a row |

The merge had no conflicts, and changed only the three files of U2. The four tests that waited for
U2 pass unchanged.

The rest of this report describes `358c9f0`, the commit under review, and the delta after it.

**At `358c9f0`, 4 of the 28 integration tests failed, because U2 had not landed.**

| Check | Result |
|---|---|
| Workspace tests without a server, on the head | 315/315 (integration tests skip) |
| clippy `--workspace --all-targets`, fmt | no lints, ok |
| Integration on PostgreSQL 17, TLS on, this branch | 24/28; the 4 below fail |
| The same with U2 (`aaf2b45`) on top, in a throwaway copy | 28/28, five runs in a row |

The 24/28 run was just before the head. Only an environment check in `the_guard_refuses_set_config`
was added after it. U2 is still changing, so run the 28 again once it has landed.
Cargo's future-incompatibility note about `block v0.1.6` is on `main` too.

## Delta after 358c9f0

- `37f7500`, tests only: `a_transaction_keeps_the_isolation_level_it_was_given`. `begin`, then
  `SET TRANSACTION ISOLATION LEVEL SERIALIZABLE` with a schema chosen. It passed at once, so **the
  adapter did not change**. Covered: as a run of its own and in one script; the first time and when
  the schema was chosen before; a normal and a read-only connection. The next statements report
  `serializable` and do not see a row that another connection commits meanwhile. The transaction
  after it is `read committed` again.
- `c6fc816`: the first line of the DDL is now `-- Rebuilt from the catalog. Not included: owner,
  grants, triggers, policies, storage options, sequences and their options, options of foreign
  tables, and changes a child table or partition makes to inherited columns.` The amendment does not
  list the options of foreign tables; I added them because they are missing as well.

Checks on `c6fc816`: without a server 316/316, clippy no lints, fmt ok. Integration on PostgreSQL 17
with TLS: 25/29; the same 4 tests wait for U2. I did not run this head together with U2.

## Tests that need U2

- `the_guard_refuses_set_config`: core does not see the write yet.
- `end_of_a_failed_transaction_is_no_success`: a typed `END` is not yet known as a commit.
- `an_edit_a_trigger_stops_says_so` and `scripts_with_postgres_strings_run_as_written`: dollar
  quotes and PostgreSQL strings are split wrongly.

To run: `DATADAM_TEST_PG_PORT=… DATADAM_TEST_PG_PASSWORD=… DATADAM_TEST_PG_TLS=1 cargo test -p
datadam-postgres`. `DATADAM_TEST_PG_TLS` needs a server with `ssl=on` and a self-signed certificate.

## Done

- Spec 5 and its tests, in `crates/datadam-postgres`. No port trait changed. No aws-lc in the tree.
- `binary_literal` writes `E'\\xDEAD'::bytea`. PostgreSQL 17 reads it the same with
  `standard_conforming_strings` on and off.
- NUL in a value or key: the adapter refuses it before sending and names the column. In typed SQL the
  driver refuses it, and the message says the same.
- Read-only amendment. The test first showed the hole: a function's `DELETE` went through after
  `set_config`. It now tries `set_config` (bare and quoted), `query_to_xml`, a user function and a
  view that calls one; in the pool and in a session; in one script, a next run and a next transaction.
  It also shows that the server refuses to switch a running transaction.
- The amendment relies on the guard for a typed `BEGIN READ WRITE` and for `CALL` or `DO` that
  commits halfway: the adapter does not stop those. U2 at `aaf2b45` counts all three as writes.

## Decisions

1. **`search_path` after a rollback** is set again only if the adapter had set it inside that
   transaction. A path the script sets itself outside a transaction then survives. Also set again
   after `DISCARD ALL`.
2. **Column origins are looked up before the statement runs**, so a failing lookup cannot report an
   executed write as failed.
3. **Pool clean-up also drops statements the user prepared**; the list in the spec leaves them.
4. **`ClientConfig::builder()` is deprecated** in rustls 0.23.49, so the ring provider is passed
   explicitly. That call is deprecated too, only for lacking post-quantum algorithms; allowed with a
   reason, because the alternative is aws-lc.
5. **`anyhow` is not a dependency**; nothing needed it.
6. **`datadam-postgres` is not in `[workspace.dependencies]`**: cargo warns while nothing uses it.
   **U5 adds that line.**

## Limits

- Text that is not UTF-8 only arrives after `SET client_encoding`; the server refuses it otherwise.
  The driver keeps the bytes to itself, so the cell is binary without a real length.
- A column with a domain type shows the base type in results: that is what the server sends. The
  structure tab shows the domain.
- DDL: sequences behind a `nextval` default, options of identity sequences and foreign tables, and
  changes a child table or partition makes to an inherited column are left out. The first line of the
  DDL did not mention these at `358c9f0`; it does since `c6fc816`.

## Remains

- The findings of QA on `13cf5a4`.

My container is removed. No other container was touched.
