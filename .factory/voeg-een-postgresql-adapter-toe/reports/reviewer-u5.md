Current verdict: **APPROVE** (round 2, pin `f739d6a`). I would merge this.

# Review: U5 PostgreSQL in the app, with docs

# Round 1 (pin `2022850`)

Verdict in round 1: **CHANGES_REQUESTED**. One should-fix; the rest was ready.

- Factory: a08e169-dirty. Ticket: TICKET-5. Role: reviewer. Local mode.
- Reviewed: `48e298b`, `92251b4`, `26fab9b` and `2022850` only. The adapter (`13cf5a4`) is left out, and so is
  the approved line in the MySQL test.
- Findings: 0 blockers, 1 should-fix, 2 nits.

## Should-fix

### S1. Changing the type while connecting leaves the app reading SQL in the wrong dialect
`crates/datadam/src/app/connections.rs` (`was_connected` in `handle_dialog`) and
`crates/datadam/src/app/responses.rs` (`Response::Connected(id, Ok(info))`).

- **Input:** a saved MySQL connection. Connect, and before it answers, edit it, pick PostgreSQL and save. Then the
  MySQL server answers. Next run `DELETE FROM t # WHERE id = 1`.
- **What happens:** saving only disconnects a connection that is already connected, so the live connection stays
  MySQL while `App::dialect` says PostgreSQL. I drove this through `App::update` with the fakes: the statement was
  sent **without the no-WHERE question**. In MySQL `#` starts a comment, so it deletes every row. The app does log
  that the types differ, but goes on.
- **Why now:** old settings could already survive such a save, but before U5 every type had the same dialect.
- **Limit:** it needs a save during the few seconds of connecting. On a read-only connection the server
  still refuses writes.
- **Should be:** the app never uses a connection whose server speaks another dialect than its config.
- **Suggested change:** in `Response::Connected`, when `cfg.driver.dialect() != info.flavor.dialect()`, drop the
  pending requests, fail the running tabs and send `Request::Disconnect`. I tried this: the connection is no
  longer used and all app tests pass. MySQL against MariaDB keeps its notice. Add the scenario as a test.

## Nits (do not block)

- **N1. ARCHITECTURE.md invariant 8 is not quite true yet.** It says each place that uses a dialect has a test
  with PostgreSQL. The DDL view in the Structure tab (`ui/tabs.rs:691`) has none: with MySQL hard-coded there, all
  tests pass. It only affects colours. Add a test, or limit the invariant to places that write or judge SQL.
- **N2. Nothing tests that `main.rs` puts each adapter in the right field.** Swapping them compiles. By reading,
  the wiring is right, and each adapter refuses the other's type (both tested), so a swap would show at once. Fine to
  leave; QA's run of the real app covers it.

## What was weighed most

**Right adapter and dialect.** `DriverConnector` matches on `cfg.driver` without a catch-all, so a new type will
not compile until it is handled. Connect and Test in the dialog both use it. Only `main.rs` names the adapters. A
saved PostgreSQL connection keeps its type and dialect through JSON. S1 is the only gap I found.

**Call site tests that can fail.** I hard-coded MySQL at each of the 12 places where the app uses a dialect, one
at a time. For 10 at least one test fails, including all seven named in the ticket. The other two are N1 and
copying cells as TSV, where the dialect changes nothing.

**README and ARCHITECTURE.md.** I compared the text with the app code, the spec and the decisions, and found
nothing wrong besides N1. The README's TLS commands work as written: with them the TLS test ran and passed.
The limits of the adapter itself I did not test one by one; that belongs to U3's review.

## Checks

| Check | Result |
|---|---|
| `cargo test --workspace` | 384 passed, 0 failed |
| clippy `--workspace --all-targets`, `fmt --check` | clean |
| PostgreSQL 17 integration, TLS included | 29/29, plus 10 unit tests |
| MySQL integration on MariaDB 10.11.10 | 11/11 |

Not run: MySQL 8.4 (known fault in the test, fix approved), PgBouncer, and the app by hand.

## For the delta round

1. S1 with its test.
2. The PgBouncer lines against the final adapter. At this pin the adapter still sends its settings as startup
   options, and the README does not say what happens to read-only when a pooler ignores those. With U3's
   setting before each statement it should hold; check that on the final head.
3. All checks again after U3 lands.

# Round 2 (pin `f739d6a`, what is newer than `2022850`)

Verdict: **APPROVE**. S1 and N1 are fixed. No new findings. Both merges in this range are clean: they change
nothing beyond their two sides.

## S1: a server of another dialect is never used

- **Nothing runs.** When the dialects differ, the app never marks the connection as connected, so nothing is
  sent to it. My scenario from round 1 is now a test through the real worker, and the `DELETE` reaches no server.
- **Nothing waits.** I followed every request that goes through the connection queue: SQL runs, table rows, structure, row
  count, the row editor, saving and deleting a row, foreign keys and the peek window. Each one is told, or is
  reset when the connection closes, as the navigator's lists are.
- **While it closes** the state stays "connecting", so a new run is queued and then fails with "connect again".
- **MySQL and MariaDB.** A successful connect does the same as before, and a MariaDB server on a MySQL connection
  is still used with a notice (tested). One change, and an improvement: after a *failed* connect or a cancelled
  password prompt, the row editor, a delete and a data tab's structure no longer keep loading.

## The rest

| Item | Result |
|---|---|
| N1, DDL view | Fixed. The test fails with MySQL hard-coded there. |
| N2, wiring in `main.rs` | Left as it is, as decided. |
| `RESET ALL` in `run.rs` | Correct: the next statement chooses the schema again, also in a transaction and after its rollback. The new test fails without the change. |
| README, PgBouncer | True. With PgBouncer 1.26.1, session pooling and `options` ignored, 29 of 30 integration tests pass, the read-only ones included. The other is the accepted wrong-password case. Without the `ignore_startup_parameters` line it refuses the connection. |
| README, two new limits | Match qa-u3 F1 and F2 in decisions.md. I did not reproduce them. |
| MySQL test line | Exactly the approved line, in its own commit. |

## Tests that can fail

I took out each part of the S1 fix, one at a time: the check, telling what waits, closing the connection, the
answer for runs during closing, the row edits, and emptying the queue. Every time at least one test failed.

## Checks

| Check | Result |
|---|---|
| `cargo test --workspace` | 394 passed, 0 failed |
| clippy `--workspace --all-targets`, `fmt --check` | clean |
| PostgreSQL 17 | 43/43 |
| MariaDB 10.11.10 and MySQL 8.4 | 14/14 each |

In this round I did not turn on TLS (the TLS test passed in round 1 on the older adapter), try transaction pooling,
or click through the app by hand.

## Merge danger

Two-way door for the code: existing MySQL connections keep their behaviour and file format. The one thing that does
not go back by itself is in the README: once a PostgreSQL connection is saved, an older Datadam loses the list.
