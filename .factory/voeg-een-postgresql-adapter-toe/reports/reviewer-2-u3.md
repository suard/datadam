APPROVE (round 3, pin 5bda0b9; rounds 1 and 2, on 358c9f0 and cfee95e, were CHANGES_REQUESTED)

# Review: U3 PostgreSQL adapter, round 1 (reviewer-2)

Factory: a08e169-dirty. Baseline `dc623a6`, pin `358c9f0`, reviewed in my own clone with `eb8b830` (U2) merged in.
One finding (B1) blocks. With B1 fixed I would merge it, after U2.

## Checks (pin plus U2)

- Integration tests: 28 of 28 pass on PostgreSQL 17 with TLS on (self-signed certificate).
- Unit tests of `datadam-postgres` (10) and `datadam-core` (144) pass. Clippy on the workspace with `--all-targets`: no lints. fmt: clean.
- Not run: the tests of the `datadam` and `datadam-mysql` crates; QA runs the full suite. No aws-lc in the dependency tree.

## Blocker

### B1. A SQL tab keeps the previously chosen schema after the user picks none, so a write can hit the wrong table

- **Where:** `crates/datadam-postgres/src/run.rs`, `run_sql`: with `schema` `None` it leaves the `search_path` as it is.
- **Input:** tables `rv_users` in both `public` and `rv_a`. In one session: run something with schema `rv_a`, then with no
  schema run `DELETE FROM rv_users WHERE id = 1`.
- **What happens:** `SHOW search_path` still gives `rv_a`, and the row is deleted from `rv_a.rv_users`, not from `public.rv_users`.
  The delete reports success. In a new session the same statement works on `public`. The app keeps one session per SQL tab
  (`worker.rs`, `session`), so changing the toolbar's schema back to none does this. The pool is not affected; it resets.
- **Should:** spec 5.2: "With no schema chosen the server's own path applies."
- **Suggested change:** remember on the client that the path came from a chosen schema. When a run comes without one and the
  transaction has not failed, send `RESET search_path` once and clear the mark. Do not reset on every run: a path the user sets with
  `SET search_path` in a tab without a schema must stay. I tried this: the path goes back, the user's own `SET` stays, and all
  28 tests pass. Think of a rollback too: it can bring back the chosen path after the `RESET`.
- **Test:** a session that runs with a schema and then without one. No test covers this now.
- **MySQL** also keeps the last database, since `USE` cannot be undone. That stays as it is; for PostgreSQL the spec says otherwise.

## Not blocking

- **N1. No test notices a TLS fallback.** The code is right: with TLS on, a server without TLS is refused, also with "accept
  invalid" (tried against a plain server). But when I changed `SslMode::Require` to `Prefer` in `wire.rs`, all tests still passed. That one
  word would let the password exchange and all data go over plain text. A unit test needs no PostgreSQL: a local listener
  that answers `N` to the TLS request. I recommend adding it in this round.
- **N2. A comment and a decision claim too much.** `wire.rs`, `begin`: "the server does not let a running transaction go back
  to writing". It does, before the first query: after `begin` on a read-only session, `SET TRANSACTION READ WRITE; DELETE …; COMMIT`
  deleted the row. In the app the guard refuses this, because `SET` counts as a write, so I found no way in for a user. A function
  called from a `SELECT` cannot do it: "transaction read-write mode must be set before any query". Correct the comment to say that the
  guard covers that case. The reason given in decisions.md (amendment to spec 5) needs the same correction.

## What I weighed most

| Subject | Result |
|---|---|
| Wrong table | Edits, fetches and counts always use the qualified name. Only B1 goes wrong. |
| More than one row | UPDATE is refused with two rows hit through inheritance (their test), DELETE too (mine), and nothing changes. A key of four columns with quotes, a backslash, `char(n)`, `timestamptz` and `numeric` finds its row and updates it. |
| Commit that was none | `COMMIT`, `END WORK`, `COMMIT AND CHAIN` and `PREPARE TRANSACTION` in a failed transaction all give an error. A deferred constraint gives an error in auto commit, in a session and in a row edit. |
| Read-only | `set_config` through a function or a view, `EXPLAIN ANALYZE` of a writing function, and a row edit after the default was switched off are all refused, in the pool or in a session. See N2 for the limit. |
| Leaks between pooled connections | On the same server process, `SET ROLE`, client encoding, time zone and default isolation level were back to normal. A run cancelled halfway through a transaction left nothing behind. |
| TLS | Strict refuses the self-signed certificate; "accept invalid" connects with TLS 1.3. From reading the code, it still checks the handshake signature. |
| Status wrapper | Follows messages cut at any byte, before and after decryption (unit test and TLS test). `status()` waits for an answer of its own; where `last_status()` is used, the previous answer was read to its end (reading). |
| Secrets in errors | A wrong password, with and without TLS, a password with a NUL and an unknown database: no message holds the password. |

**Do the tests notice a mistake?** I broke the safety code in 12 ways, one at a time. The tests caught 11: the read-only restore, `READ ONLY` in
`begin`, both commit checks, the row count, the rollback and both resets in the pool, the status refresh, strict certificates and the
path after a rollback. The twelfth is N1.

## Spec and standards axes

- **Spec:** 5.1 to 5.4 are followed, except for B1. No port trait changed, and only `PgConnector` is public.
- **dev-1's decision 4** (ring provider although deprecated): fine. It is limited to one `expect` with a reason, and the alternative brings in aws-lc.
- **Standards:** no findings. Modules follow the spec's file list, the comments give reasons, and the commits follow the style of `git log`.
- As asked, I left out the test for `SET TRANSACTION ISOLATION LEVEL` and the first line of the DDL.

**Merge danger:** two-way door. Nothing opens the adapter until U5, so B1 cannot reach a user before then.

My containers `dd-reviewer-2-postgres`, `dd-reviewer-2-plain` and `dd-reviewer-2-pg2` and my clones are removed.

# Round 2: delta `358c9f0..cfee95e` without the U2 merge

**CHANGES_REQUESTED** for one small should-fix (S1), a side effect of the B1 fix. B1 itself is fixed, and so are N1 and N2.

## Checks on `cfee95e`

- Integration tests: 30 of 30 on PostgreSQL 17 with TLS. Unit tests: 11 in `datadam-postgres`, 144 in `datadam-core`.
- Clippy on the workspace with `--all-targets`: no lints. fmt: clean. The tests of `datadam` and `datadam-mysql` were not run; the delta does not touch them.

## Should-fix (blocks)

### S1. Behind a pooler that ignores startup options, every run without a schema now fails

- **Where:** `crates/datadam-postgres/src/wire.rs`: `driver_config` declares `datadam.chosen_schema` only as a startup option, and
  `choose_schema` then does `SHOW datadam.chosen_schema`.
- **Input:** PgBouncer 1.26.1, `pool_mode=session`, `ignore_startup_parameters=options`, on fresh server connections.
- **What happens:** connecting works. Then `execute("SELECT 1", None, …)` gives
  `unrecognized configuration parameter "datadam.chosen_schema"`, in the pool and in a session. The app loads a table's rows without a schema
  (`worker.rs`, `SelectTable`), so from reading that code opening a table fails too, as does a SQL tab without a schema. After a run
  with a schema on the same connection it works, so it comes and goes. With the sources of `13cf5a4`, before the B1 fix, the same runs work.
- **Should:** keep working there, as before the fix.
- **Suggested change:** drop the startup option and send `SET datadam.chosen_schema TO ''` once after connecting. The server then knows the
  setting, and `RESET ALL` keeps it, empty. I tried this: it works through that pooler, and all 30 integration tests pass.
- **Test:** a pooler is not needed. A unit test that `driver_config` does not name the setting keeps it out of the startup options.

A PgBouncer that does not ignore `options` refuses the connection outright, on `bytea_output`. That was so before this delta and follows from
spec 5.1, so it is not a finding. A README line in U5 may help: connect directly, or set `ignore_startup_parameters=options`.

## Trying to break the mark

Each case ran in a session of its own on PostgreSQL 17.

| Case | Result |
|---|---|
| Savepoints: chosen, none and chosen again, then back past each savepoint, release, commit | Right path every time |
| `RESET ALL`, `DISCARD ALL`, `RESET search_path` typed by the user; `RESET ALL` also in a transaction that is rolled back | Right path. A `DISCARD ALL` in a script with a schema brings the schema back for the next statement |
| `SET LOCAL` then commit; `SET` in a transaction, then commit or rollback | The user's path holds as long as PostgreSQL says, then the right one follows |
| Extra `SHOW` in a failed transaction | Not sent. The statement gives the server's own error, and `ROLLBACK TO` and `COMMIT` behave as before |
| Extra `SHOW` in a fresh transaction | `SET TRANSACTION ISOLATION LEVEL` still works after it, also after a `SET LOCAL search_path` |
| Schema names `o"dd, x`, `order`, `É\x`, `$user` | Mark and path match, so none brings the server's path back |
| The user sets or resets `datadam.chosen_schema` | The tab can then keep the chosen schema with none selected, until a schema is chosen again. Only by naming our own setting, so not a finding |
| Pooler | S1 |

## Other points

- **B1 fixed.** Mark and path are set in one batch and roll back together. That is better than my suggestion, which could go wrong after a rollback.
- **N1 fixed.** With `SslMode::Prefer` the new test fails, as it should.
- **N2 fixed.** The comment on `begin` and decisions.md now say what is true.
- **Isolation test:** good. It checks the level and that another connection's commit stays unseen, normal and read-only.
- **DDL line:** names everything from the amendment, and the options of foreign tables as well.

## Still present at the time of writing

Nothing of this round has been cleaned up yet. All of it is mine:

- Containers `dd-reviewer-2-postgres` and `dd-reviewer-2-bouncer`.
- In `/private/tmp/claude-501/s/934156508699/scratchpad`: the clone `u3`, the build directories `t1` and `t2`, the directories `tls` (a throwaway
  self-signed key and certificate) and `pgb`, and the files `wire_fix.rs`, `test.log` and `clippy.log`.

# Round 3: delta `cfee95e..5bda0b9`

**APPROVE.** S1 is fixed and I would merge this. **Nothing left has to block landing.** F1 below can be a follow-up.

## Checks on `5bda0b9`

- Direct, PostgreSQL 17 with TLS: 30 of 30 integration tests, 13 of 13 unit tests of `datadam-postgres`, 144 of 144 of `datadam-core`.
- Integration tests through PgBouncer 1.26.1 (session pooling, `ignore_startup_parameters = options`): 29 of 30. The one that fails is
  `errors_say_what_went_wrong`, at the wrong password, a case decisions.md accepts for PgBouncer. My pooler also logs in as `postgres`
  whatever the client sends. For that reason `what_the_app_relies_on_holds_without_startup_options`, which needs its own role, fails
  through it; it passes directly.
- Clippy on the workspace with `--all-targets`: no lints. fmt: clean. The tests of `datadam` and `datadam-mysql` were not run; the delta does not touch them.

## What I checked

My probes ran directly and through that pooler, against a database with other defaults (`standard_conforming_strings = off`,
`bytea_output = escape`, `datestyle = 'German, DMY'`), on a normal and a read-only connection.

| Subject | Result |
|---|---|
| S1: runs without a schema through the pooler | Work, in the pool and in a session. A unit test keeps the mark out of the startup options |
| Reused pooled connections, after a script that set all four settings wrong | All settings right again, three times in a row |
| Typed `RESET ALL`: alone, in a transaction with commit, with rollback, open over two runs, failing afterwards, in an already failed transaction, back to a savepoint | All settings right in the next run, with and without a chosen schema. A string `'a\'` and a `bytea` value read right |
| Typed `DISCARD ALL`, alone and refused in a transaction | The same |
| Read-only: a writing function in a `SELECT`, after `RESET ALL` or `DISCARD ALL`, in and after a transaction, in manual commit | Refused every time, and the row was still there |
| Read-only: `count_rows`, `fetch_row` and `fetch_referenced` on a view that calls that function, and a row edit, three times on reused connections | Refused every time |

Behind the pooler, `default_transaction_read_only` shows `off` between a `RESET ALL` in an open transaction and its end. That is harmless: the open
transaction itself stays read-only, and the setting is back before the next statement that starts one.

## Not blocking: follow-up

- **F1. After a typed `RESET ALL`, the rest of the same script no longer uses the chosen schema.**
  - **Where:** `crates/datadam-postgres/src/run.rs`, `run_sql`, the `undone` match: it has `["DISCARD", "ALL"]` but not `["RESET", "ALL"]`.
  - **Input:** schema `rv_ro` chosen, script `RESET ALL; SELECT del()` with `del` in `rv_ro`.
  - **What happens:** `function del() does not exist`. By the same route, a `DELETE FROM users` after it would go to `public.users` if that exists.
    The next run is right again.
  - **Should:** go back to the chosen schema, as after `DISCARD ALL`: add `["RESET", "ALL"]` to that arm.
  - **Why it need not block:** the user typed the reset, and it only lasts for that script. It was already so before this delta, and I should have named it in round 2.

## Still present at the time of writing

Nothing is cleaned up. The refused command of round 2 covered these removals, so under gate-rules.md I leave them. All of it is mine:

- Containers `dd-reviewer-2-postgres` and `dd-reviewer-2-bouncer`, both running. The first also holds my test database `rvodd`.
- In `/private/tmp/claude-501/s/934156508699/scratchpad`: directories `u3`, `t1`, `t2`, `tls` and `pgb`; files `wire_fix.rs`, `probe_old.rs`, `test.log`,
  `clippy.log`, `test3.log`, `clippy3.log` and `p.log`.
