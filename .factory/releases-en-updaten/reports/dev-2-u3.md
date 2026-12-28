# U3: adapters for updating on macOS (dev-2)

- Factory: 1a7fd1d-dirty. Branch `factory/releases-en-updaten/u3`, not pushed.
- **Head: d9d98e56bd4c74e51f7bfe1d57e421c5de390980**. Contains `main` 82b3e58 and U2 at 6d09506, both merged in.
- Checks (this tree): tests 510/510 · clippy `-D warnings` ✓ · fmt ✓
- U3's own commits: `40e7bdc` (releases) and `71e48ff` (installer). The last commit holds QA's findings on U2.

## Built

| Part | Where |
|---|---|
| `GitHubReleases` (`system()`, `at()`) | `crates/datadam-infra/src/releases.rs` |
| `MacInstaller` (`system()`, `at()`) | `crates/datadam-infra/src/mac_app.rs` |
| `Unsupported`, for other systems | `crates/datadam-infra/src/unsupported.rs` |
| Local test server, throwaway keys | `crates/datadam-infra/src/testing.rs` (tests only) |

`ureq` came in with `http`, `httparse`, `ureq-proto` and `utf8-zero`. `cargo tree` finds no `aws-lc-rs`.

## For U4

- In `main.rs` use `datadam_infra::GitHubReleases::system()` and `datadam_infra::SystemInstaller::system()`.
  `SystemInstaller` is the right one for each system, so no `cfg` is needed.
- **Run a prepare on one thread, from `begin` to the end** (core's `prepare` in one `blocking` call does that). The
  lock remembers its thread: that is how `clean_up` tells its own failed prepare from another job (D22).
- `install` refuses a staged version that is not newer than the app on disk, with `Install("Version … is already installed")`.

## Decisions

1. **Redirects are followed by our own code**, at most 10, so that each address is checked before it is visited. In a
   test build plain `http` is allowed to a loopback IP address only; `localhost` is not accepted.
2. **The network is read on a separate thread.** Cancelling takes about 0.1 s, also when the server is silent. The
   thread ends by itself later, at the latest at its time limit.
3. A check gets at most 30 s for the body as a whole, so a server that drips bytes cannot hold it.
4. A missing zip (404) gives `Server`, not `NoRelease`: there is a release, only its file is missing.
5. A wrong certificate counts as `Unreachable`, so a hotel's login page does not use up the day's check.
6. The staged files are flushed to disk before the rename, against a power cut.
7. A permission error while changing files gives the text about App Management.

## Found on the way

**A lock that stayed for a moment.** `install` right after `stage` sometimes gave `Busy`. While another thread starts
a program, that program shares the lock file for a moment, so closing ours did not release it. The lock is now
released explicitly. Before: failures in 2 of 11 runs. After: none in 20 runs of the installer tests, nor in the 42
runs of all the crate's tests, three at a time.

## Tried by hand

| What | Result |
|---|---|
| Real GitHub over HTTPS, reading only (`cli/cli`) | download after a redirect: size and hash right; missing file: `NoRelease`; expired certificate: `Unreachable` |
| Disk full while downloading, and while unpacking (small disk images) | `DiskFull`, app unchanged, nothing left |
| APFS image | installed |
| HFS+ image | error "cannot replace an app in one step", app unchanged |
| exFAT image | refused as `Untrusted`, app unchanged. macOS adds `._` files there, so the message is not the real reason. I left this: an app on exFAT is rare |
| `relaunch` with a temporary app and `HOME` (`DATADAM_TEST_UPDATE=1`) | started from the right bundle, with that `HOME`. The program ends by itself |

## Not checked

- The App Management message: it needs `/Applications` (spec 11, for the human).
- A real translocated app; the test uses a path with `AppTranslocation` in it.
- That the crate compiles on Linux or Windows: I did not try.
- `relaunch` is skipped in a normal test run, because it registers a temporary app with macOS.

## QA's findings on U2 (D28, one separate commit)

| # | Done |
|---|---|
| Q1 | `bundle` removes the app and zip it made itself when a later step fails; what was there before stays. Test first |
| Q2 | `bundle` accepts only a program, not a library. Test first |
| Q3 | README: start without a `dist` folder |

**For QA of U3:** `bundle` can recognize a real test build of the **app** only once U4 wires `GitHubReleases::system()` in
`main.rs`: until then the app reads neither the keys nor the address. So check that in U4's round, not in U3's. I did not
touch the address constant (D25).

---

# Delta after review round 1

- **New head: 72f7ba5cce02798be3236c80baa7d9694396e356**, not pushed. New since 4f2dece: `d9d98e5` (D28, described above) and this one commit.
- Checks (this tree): tests 518/518 · clippy `-D warnings` ✓ · fmt ✓. All tests of `datadam-infra`, with the lock and
  server tests, another 30 times, three at a time: no failures.

Each point had a failing test first, except N3, which only removes a copy.

| Point | Done |
|---|---|
| D33 (S1) | The folder is made with mode 0700. Before each use it must be a real folder of this user that nobody else can write to; otherwise an `Install` error that names the folder, and nothing is touched. `clean_up` and `staged` then do nothing. `lock` is opened with `O_NOFOLLOW`, without emptying it |
| D34 (S2) | `check` refuses a higher `LSMinimumSystemVersion`: "Datadam 0.2.0 needs macOS 99.0 or newer, and this is macOS …". It runs both when staging and when installing. A minimum that is not a version is refused too |
| N1 | The error is retried. A test with 8 threads for 1.5 s failed on it before, and now only sees `Busy` |
| N2 | A program that cannot be executed gives "Datadam 0.2.0 cannot be started" |
| N3 | The tests use `envelope::hex` |
| D35 (A1) | `clean_up` keeps `previous` while the app on disk is newer than the running one |

**Two additions of mine to D35, with the same promise:**

- `install` keeps the existing `previous` when the version it replaces never started. Otherwise 0.1.0 → 0.2.0 → 0.3.0 without
  a restart would leave the untried 0.2.0 as the only way back.
- `previous` also stays when the version of the app on disk cannot be read.

**For U4:** after an update, `.datadam-update` disappears only when the **new** version calls `clean_up`.

**Limits:** the check looks at owner and mode, not at access lists (ACLs); neither `/Applications` nor `/Users/Shared` has one on
this Mac. I tested the owner check with a folder of root, not with a second user account.

# Delta after review round 2 (N4, N5)

- **New head: 5cc111347d98b04a8ce27dba1d01e8c8e6014c76** (1 commit on 72f7ba5), not pushed.
- Checks (this tree): tests 520/520 · clippy `-D warnings` ✓ · fmt ✓. All tests of `datadam-infra` another 20 times: 5 each
  under umask 022, 000, 002 and 077, no failures.
- **N4**: fixed, with a failing test first. `clean_up` frees its own lock when the folder is gone or not trusted, so "Try
  again" works without a restart.
- **Found with N4, also with a failing test first:** when another Datadam had made the folder anew in the meantime, our
  `clean_up` took that folder for its own and removed the other's download. `take_lock` now checks that the locked file is
  still the one in the folder, and otherwise takes the lock again. This is slightly more than N4 asked, so please look at it.
- Staging without a download now says "The download is gone".
- **N5**: the tests set the modes they need themselves.

# Delta after QA

- **New head: 4978ec622df4f2c123dee5076e3393acd0c399e4** (1 commit on 5cc1113), not pushed.
- Checks (this tree): tests 527/527 · clippy `-D warnings` ✓ · fmt ✓. All tests of `datadam-infra` another 24 times, two at a
  time beside a build: no failures.
- **Trial merge with u4** at b1ee2dc, in a throwaway clone: no conflicts, 577/577 tests pass. No clippy run there.

Each point had a failing test first.

| Point | Done |
|---|---|
| D39 (Q1) | A `clean_up` on the thread that still has the lock comes from an update that failed before it was staged: it removes only `work`. What was staged before stays. All other uses are unchanged |
| D40 (Q2) | `UpdateError::AlreadyInstalled(Version)`, from `begin` (before the lock and the download) and from `install`. In core: `prepared` and `installed` go to `Installed`, and a restart that was asked for goes on; `at_start` gives `Relaunch(version)`. Only when that version is newer than the running one, otherwise it is an ordinary failure |
| D41 (Q3) | "Datadam may not change what is in <folder>". The App Management text comes only when the swap is refused although our folder and the app's folder are writable |

**Behaviour that changed in core:** `prepare` no longer calls `clean_up` when `begin` fails. Nothing was started then, and what is there
can belong to another Datadam. `begin` tidies up after itself. The docs of the port say so.

**For dev-1 (u4):**

- `UpdateError` has one more variant. Nothing in u4 at b1ee2dc needs a change for it.
- `FakeInstaller` is unchanged: `failing(InstallerCall::Begin, UpdateError::AlreadyInstalled(v))` simulates it.

**For the reviewer:** a cancel right after staging still does a full clean-up, as D12 asks. If another Datadam's version was staged before,
staging had already replaced it by then.
