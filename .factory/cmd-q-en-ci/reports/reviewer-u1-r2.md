APPROVE

# Review: U1 of cmd-q-en-ci, round 2 (reviewer)

- Factory: 1a7fd1d-dirty. Delta 00eddc0..15b176d347360092d3268eb5baa3c504f29ea786 (a42363c, 6be0bc4, 15b176d), in my own clone.
- No findings. I would merge this.
- Closing the connection at the same time as its sessions is safe on MySQL, MariaDB and PostgreSQL, and faster on a healthy server too.

## Checks on the pinned commit

| Check | macOS | Linux container (Ubuntu 24.04 arm64, normal user) |
|---|---|---|
| `cargo test --workspace --locked` | exit 0, 591 passed, plus `quit_hook` | exit 0, 553 passed |
| clippy `--workspace --all-targets --locked -- -D warnings` | exit 0 | exit 0 |
| `cargo fmt --all --check` | clean | not run |

## The risky point: sessions and connection close together

**From the code of the drivers**

- **A session is never part of the pool.** MySQL/MariaDB opens it with `Conn::new` (`datadam-mysql/src/lib.rs:555`), PostgreSQL with
  `wire::connect` (`datadam-postgres/src/lib.rs:247`). Each has its own socket, so closing the pool cannot reach it.
- **MySQL/MariaDB** (mysql_async 0.37.1): `Pool::disconnect` closes the idle connections and waits for the ones that the pool lent out.
  A session is not among them, so neither waits for the other.
- **PostgreSQL** (deadpool 0.13.1): `Pool::close` drops the idle connections and refuses new requests. It waits for nothing. A
  connection that is in use finishes its work.
- **The session's own close has not changed:** first `ROLLBACK`, and only after the answer the disconnect. `Disconnected` is still sent
  after all of that.
- **No new session can slip in:** the connection is still removed from the list first, and `session()` checks that again.

**On real servers** (MySQL 8.4, MariaDB 11, PostgreSQL 17; my own containers)

Eight tabs, each with an open transaction that locks a row, then an ordinary `Disconnect` through the real worker and drivers. Right after
the answer, another connection asked for all the locks with `NOWAIT`.

| | Before (`worker.rs` of 00eddc0) | Now | Locks free at once | Changes rolled back |
|---|---|---|---|---|
| MySQL | 19-20 ms | 3-6 ms | yes, 8 of 8 | yes |
| MariaDB | about 5 ms | about 1 ms | yes, 8 of 8 | yes |
| PostgreSQL | 7-8 ms | about 1 ms | yes, 8 of 8 | yes |

I also had a grid edit, which uses the pool, wait for the lock of one of those tabs during the `Disconnect`. Before and now, on all three
servers, the tab was rolled back and the edit was then saved and reported as saved. The server had as many connections left as before.

**One difference, not a finding.** On MySQL/MariaDB, the 2 seconds for a running grid edit now start together with those of the
sessions, not after them. When quitting on a very slow server, an edit gets less time in total. It is still saved completely or not at all, and
the spec asks for a quick quit.

## The other changes

| Finding | Result |
|---|---|
| S1 | Fixed. The new test, with three tabs and a server that never answers, passes with its limit of 3 seconds. The time no longer grows with the number of tabs |
| N1 | Fixed. The line is logged once, only on macOS, and what it says is true: File > Quit does ask. If the hook works, nothing is logged |
| N4 | Fixed. `launched` and its comment say what it means |
| Merge of `main` | No conflicts, and no changes of its own |
| `decisions.md` | D1 to D5 match what we found and decided. N2 and N3 are follow-ups (D5) |

## Not checked

- The real app; QA does that now.
- A server that really drops off the network, and connections with TLS. The slow case is tested with a fake that never answers.

**Merge danger:** low for this delta. The change in `worker.rs` also holds for an ordinary Disconnect on every system, and that is what I
tested on the real servers.
