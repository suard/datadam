APPROVE

# Review round 3: U3 delta (reviewer-2)

- Factory: 1a7fd1d-dirty. Delta 72f7ba5..4978ec622df4f2c123dee5076e3393acd0c399e4, in my own clone.
- Everything asked for is in and works. 1 new nit. I would merge this.

## The fixes

| Point | Result | How checked |
|---|---|---|
| N4, D36: lock after the folder is gone | Fixed | Folder deleted, or opened to everyone, during an update: the attempt fails, and after removing the folder the next one works on the same and on another thread |
| N5, D36: umask | Fixed | All 28 installer tests pass with umask 000, 002 and 077 |
| Extra lock check (5cc1113) | Correct | See below |
| D39: a failed prepare | Fixed | 355 failing prepares from 8 threads in 8 seconds (no zip, junk, wrong version) beside a staged 0.2.0: it was never gone, and then installed |
| D40: already installed | Fixed | With the real adapters: no request to the server, state `Installed`, and `restart` gives `Relaunch` |
| D41: folder not writable | Fixed | Read and ran the developer's tests: the folder is named, App Management is not |

## The lock

- 8 threads, half sharing one installer, while another thread kept removing the folder (over 4,000 times in 5 runs): never two
  holders of the same lock, no thread kept a lock after its clean-up, no deadlock, and updating worked afterwards.
- In that test a holder sometimes found another's file in `work`. I traced those cases in 4 of the runs: the writer always held the lock
  of an *earlier* folder and wrote through the same path. That needs someone to delete the folder in the instant between
  `begin` and creating the download. The app is safe: staging still checks the signature, identifier and version.
- If the lock is lost during an update, `clean_up` removes nothing that another Datadam has made. The developer's test covers this.

## Which copy is removed, with two Datadams

| Situation (A installs or stages, B still runs 0.1.0) | Result |
|---|---|
| A staged 0.2.0, B's prepare fails | A's copy stays |
| A installed 0.2.0, B's prepare fails, or B cleans up fully | 0.1.0 stays in `previous` |
| B staged 0.3.0 itself and is then cancelled | only B's copy goes, `previous` stays |
| 0.2.0 starts and cleans up | everything goes, as intended |
| A is killed between the swap and the second rename, B's prepare fails | 0.1.0 stays, in `ready` |
| The same, and B cleans up **fully** | 0.1.0 is removed: N6 |

## Nit (does not block)

- **N6** `mac_app.rs:356` (`clean_up`): after a kill between the swap and the second rename, the old version is still in `ready`. A full
  clean-up by another Datadam that still runs 0.1.0 removes it, although 0.2.0 has never started (reproduced). It needs a kill in
  that short moment, a second Datadam that then cleans up, and a 0.2.0 that does not start. The app on disk is whole.
  Possible fix: when the app on disk is newer than the running one and `previous` is empty, move an older `ready` to `previous`.

## Checks

| Check | Result |
|---|---|
| Tests of `datadam-core`, `datadam-infra` and `datadam-release` | exit 0 |
| Clippy `-D warnings` of `datadam-core`, `datadam-infra` and `datadam` | exit 0 |
| `cargo fmt --all --check` | clean |

**Not run:** tests of the app and the drivers (QA runs the full suite), `relaunch` for real, a second user account, and anything in
`/Applications`. My two-Datadam probes used separate installers in one process, not separate processes. **Still open for U4:**
`bundle` must refuse the real app when built with either test variable.

---

# Round 2 (verdict then: APPROVE)

# Review round 2: U3 delta (reviewer-2)

- Factory: 1a7fd1d-dirty. Delta 4f2dece..72f7ba5cce02798be3236c80baa7d9694396e356, in my own clone.
- All agreed fixes are in and work. 2 new nits, neither blocks. I would merge this.

## The fixes

| Point | Result | How checked |
|---|---|---|
| D33 (S1) folder | Fixed | A folder open to everyone with a planted 0.9.0: `at_start` continues, an update gives an error, nothing in the folder or the app changes. The links (folder and `lock`) are covered by the developer's tests, which I read and ran |
| D34 (S2, N2) can it start | Fixed | Checked when staging and again when installing. A zip made by the real `bundle` tool still stages and installs |
| N1 retry | Fixed | The new test with 8 threads passes, also on a second disk |
| N3 | Fixed | |
| D35 (A1) `previous` | Fixed | Read and ran the developer's test. The two additions are right: the kept version is always the last one that is known to have started |
| D28 | Fixed | `bundle` cleans up only what it made itself: `create_dir` fails if the app exists. Tests for a library and a half program pass |

## A legitimate folder is not refused

| Situation | Result |
|---|---|
| Folder left with mode 755 (made by the code of round 1), 750 or 700, with leftovers in it | updates |
| Three updates in a row, with and without a clean-up in between | each installs, `previous` is right each time, and the folder is gone at the end |
| Updating under umask 000, 002 and 077 | the folder is 0700 each time and the update tests pass (three other tests fail, see N5) |
| App on an external APFS disk where macOS ignores owners | all installer tests pass |

An app on exFAT was already not updatable in round 1; I could not test it further, because the test app cannot be signed there.
A folder that belongs to another user of the Mac is refused, as D33 asks. That includes one made by running Datadam with `sudo`.

**A refused folder leaves the app usable:** Datadam starts normally and the app on disk is untouched. After removing the folder,
as the message says, the next update installs without a restart.

## Nits (do not block)

- **N4** `mac_app.rs:304` (`clean_up`): it returns before freeing the lock when the folder is gone or no longer trusted. Input: the
  user deletes `.datadam-update` during a download. Staging then fails correctly, but this Datadam keeps the lock: "Try again" gives
  "Another Datadam is updating" on another thread, and "The folder of the update is gone" on the same one, until a restart
  (reproduced). The app itself keeps working. `clean_up` already had this early return in round 1; I missed it then.
  Should be: when this thread holds the lock, always free it. Small enough to take along in the next change to this file.
- **N5** Three installer tests assume the usual umask 022. With 000 or 002 all three fail, with 077 one does. They make the
  folders themselves or compare modes; the product code is fine. It only matters to a developer with another umask.

## Checks

| Check | Result |
|---|---|
| Tests of `datadam-infra` and `datadam-release` | exit 0 |
| Clippy `-D warnings`, same crates | exit 0 |
| `cargo fmt --all --check` | clean |

**Not run:** the other crates (unchanged in the delta; QA runs the full suite), a second user account, `relaunch` for real, and
anything in `/Applications`. **Still open for U4:** `bundle` must refuse the real app when built with either test variable.

---

# Round 1 (verdict then: CHANGES_REQUESTED)

# Review round 1: U3 (reviewer-2)

- Factory: 1a7fd1d-dirty. Baseline 6d09506, head 4f2deceecfb07324d8787743c40d2e00f47fc0cf, in my own clone. D28 is not in it.
- No blockers, 2 should-fix, 3 nits, 1 point for the architect.
- The core of it is good: the swap is atomic, nothing from a download runs before it is verified, and the network
  code only visits addresses it has checked. Both should-fixes are small additions to `mac_app.rs`.

## Should-fix

**S1. The `.datadam-update` folder is trusted whoever made it, also when it is a link.** `mac_app.rs:117` (`Places::lock`, `make_dir(&self.root)`)
- `make_dir` accepts anything that already exists. Reproduced with temporary folders:

| Already there | What happens |
|---|---|
| `.datadam-update` is a link to a folder that holds `work`, `ready` or `previous` | `begin` deletes everything in that `work`, `clean_up` also in `ready` and `previous` |
| `.datadam-update/lock` is a link to a file | that file is emptied |
| a folder open to everyone, with an ad hoc signed "0.9.0" in `ready` | with automatic updating on, `at_start` installs it. No signature of ours is involved: `codesign` accepts any ad hoc signature |

- When it matters: where someone else can create files beside the app but cannot replace the app itself, such as
  `/Users/Shared`. In `/Applications` only admins can write, and they can replace the app anyway. I did not test with a second
  user account; the three results above are from one account.
- Should be: create the folder with mode 0700, and before using it check without following links that it is a real folder,
  owned by the current user and not writable by others. Otherwise give an error and touch nothing. `staged`,
  `install` and `clean_up` need the same check. Open `lock` without following links (`O_NOFOLLOW`) and without truncating.

**S2. An update that needs a newer macOS replaces a working app.** `mac_app.rs:381` (`check`)
- Input: a correctly signed 0.2.0 with `LSMinimumSystemVersion` 99.0. `stage` and `install` both give `Ok` (reproduced).
- What happens: by that key macOS refuses to open such an app, so after quitting the user has no Datadam that starts, and has
  to find `previous` in a hidden folder. I did not try opening it.
- Should be: `check` compares `LSMinimumSystemVersion` with the running system and refuses, so the current app stays.
- Why now: today every release says 13.0, so it cannot happen yet. But the check has to be in the versions people already
  have on the day the minimum goes up; adding it then is too late. Spec 6.2 does not list it, so the architect should
  add it there.

## Nits (do not block)

- **N1** `mac_app.rs:118-120`: when another Datadam removes the folder at that moment, `File::create` can also fail with "Invalid
  argument", which is not retried as `NotFound` is. The user then sees "Updating failed" instead of `Busy`. Seen 4,532 times
  in an 8-second stress test with 8 threads, so rare in real use. The app is not touched.
- **N2** A signed app whose program is not executable is installed as well (reproduced). `bundle` always sets that bit, so this
  needs a faulty release tool. Cheap to add next to S2.
- **N3** `crates/datadam-infra/src/testing.rs:59` still writes out the hex conversion that `envelope::hex` now offers.

## For the architect

- **A1. A failed prepare in a second Datadam removes the kept old version.** Datadam A installs 0.2.0 and keeps 0.1.0 in
  `previous`. Datadam B, still running 0.1.0, starts a prepare that fails; core's `prepare` calls `clean_up`, which
  also removes `previous`, before 0.2.0 has ever started. D23 covers this only within one process. By reading, not
  reproduced. Proposal: after a failed prepare remove only `work`, or let `clean_up` keep `previous` while the app on disk is
  newer than the running one.

## What I looked at hardest

| Subject | Result |
|---|---|
| Left without a working app | Swap is one system call, and all checks come before it. After it, nothing can turn into an error. An older leftover is never swapped back. Open: S2 |
| Code running before it is verified | None. Only `ditto`, `plutil` and `codesign` touch the unpacked files; signature, size and hash come before unpacking |
| Tricks in the zip | `../`, an absolute path, a file through a link, and a resource link to `/etc/hosts` were all refused, and nothing was written outside `work`. They would need our key anyway |
| Tricks in the folder | S1 |
| Redirects | Followed by our own code, each address checked first, at most 10. Plain `http` only from a loopback base to a loopback IP address |
| TLS | By hand, over the internet: a self-signed certificate and an unknown root are refused as `Unreachable`. The wrong-host test site timed out, so that case is not proven. No `aws-lc` in the workspace |
| Lock and thread rule | Stress test, 4 threads sharing one installer and 4 with their own: 6,136 locks taken, never two at once, no download removed by another. A thread is busy during its own prepare, so reuse of pool threads is safe |
| `bundle` with a real app built with a test variable | **Not checkable yet:** `main.rs` still uses the `NoUpdates` placeholder, so the app calls neither `public_keys()` nor `base_url()`. Leave to U4: build the app with each variable and check that `bundle` refuses it |

## Spec conformance (section 6, U3 in 11)

Ports, paths, URLs, time limits, user agent, `ditto`, `plutil`, `codesign`, swap and `relaunch` follow the spec. Every failure
that spec 11 lists for U3 has a test, and they compare the app byte for byte. The developer's choices 1 to 7 are fine,
including the explicit unlock. D22's thread rule is implemented and documented in the code.

## Checks

| Check | Result |
|---|---|
| Tests of `datadam-core`, `datadam-infra`, `datadam-release` | exit 0 |
| Clippy `-D warnings` of `datadam-infra`, `datadam-release`, `datadam` | exit 0 |
| `cargo fmt --all --check` | clean |

**Not run:** tests of the app, MySQL and PostgreSQL (QA runs the full suite), `relaunch` for real (it registers an app with
macOS), and anything in `/Applications`.

**Merge danger:** low now, because the app does not use these adapters until U4. After a public release it is a one-way door:
installed apps update with the code they have, so S1 and S2 must be in the first release.
