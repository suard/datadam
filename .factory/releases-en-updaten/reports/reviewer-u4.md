APPROVE

# Round 4 (last delta)

- Pin `0347c8700174b98a327176ead787cceb3d105415`, delta `5b9eadf..0347c87` (`f34cae6`, `0347c87`), judged against D44 and D45. Own clone, removed afterwards.
- N5 and N6 are fixed, the texts match the code, and there are no new findings. **I would merge this.**

## Checks

| Check | Result |
|---|---|
| `cargo fmt --all --check` | clean |
| `cargo clippy --locked --workspace --all-targets -- -D warnings` | clean. A first run failed only on my own probe file |
| `cargo test --locked -p datadam -p datadam-core -p datadam-infra -p datadam-release` | all pass |

Not run: the end-to-end test (it ran in round 3; the only app code that changed since is `prepare`) and the tests of `datadam-mysql` and `datadam-postgres`. QA runs the full suite.

## N5: fixed

- **Own probe**, the same as in round 3 (real app, worker and `MacInstaller`): `fetch` panics, the strip says "Something went wrong in Datadam", and the next try installs 0.2.0. In round 3 that second try said "Another Datadam is updating".
- The other probes of round 3 give the same results as then: a normal quit with a staged version, a newer version already on disk, and the clean-up at the start.
- By reading: the guard exists only after `begin` worked, so another Datadam's files are still left alone (D39). It runs on the thread that began, also on a panic, and not after success.

## N6: fixed

The README names the folder and its size, and says that it can be deleted.

## Texts compared with the code

| Text | Code |
|---|---|
| Which builds can lose connections | the fix is of 28 December (`19d527d`, `b2490d2`); version 0.1.0, not released yet, has it |
| Folder of `connections.json` and `settings.json` on macOS | the folder the end-to-end test uses with the real app |
| *Update automatically* needs *Check automatically*; turn it off after going back | `started`, `checked`, `set_auto` |
| GitHub sees the IP address and the version | user agent `Datadam/<version>` in `releases.rs` |
| "you may not change" the folder | `Blocked::NotWritable`: no Update button |
| Two files in the draft, `notes.md` as its text, nothing published by itself | `release.yml`, `sign.rs` |
| `bundle` never replaces an app or zip; notes stop at 8,000 characters | `bundle.rs`, `notes.rs` |
| First release: 0.1.0 and its section are there, the public key is not | `Cargo.toml`, `CHANGELOG.md`, `update-key.pub` |
| `ARCHITECTURE.md`: `before_start`, where changes go, which tests are skipped | the files exist, and two tests ask for `DATADAM_TEST_UPDATE`, as it says |

The shorter "Rules for contributors" loses nothing important: `ARCHITECTURE.md` has those rules.

**Not checked:** what GitHub and Apple do (required reviewers per plan, "Prevent self-review", the Gatekeeper buttons, the hour for Open Anyway). Those come from the sources in `docs.md`, and the human sees them at the first release.

Standards: no findings. Both commits follow the repo's style.

---

# Round 3 (kept as written)

APPROVE

# Round 3 (part 2)

- Pin `5b9eadfe11a4ef57ff5b06928238ca9352e9970b`. Reviewed: `0ce6cfe`, `b1ee2dc`, `da2fae4`, `6d78cbb`, the merge `5b9eadf`, and how the app uses U3. U3's own code was approved by reviewer-2 and I did not review it again. Decisions up to D41.
- N4 is fixed. No blockers or should-fixes, 2 nits. **I would merge this.** The checks for the human in spec 11 still come before a release.
- The merge has no conflicts and no changes made by hand. Own clone, removed afterwards.

## Checks

| Check | Result |
|---|---|
| `cargo fmt --all --check` | clean |
| `cargo clippy --locked --workspace --all-targets -- -D warnings` | clean |
| `cargo test --locked -p datadam -p datadam-core -p datadam-infra -p datadam-release` | all pass |
| End-to-end test, run once | passes, 44 s; the third scenario quit after 2.0 of 85.2 MB |

Not run: the tests of `datadam-mysql` and `datadam-postgres` (not touched; QA runs the full suite).

## The real installer together with the app's rules

Own probes: the real `App`, worker and `MacInstaller` on small signed apps in a temporary folder, with a fake release source.

| Situation | Result |
|---|---|
| Automatic update, then a normal quit | staged, and 0.2.0 is on disk after the quit. The developer's tests cover this only with fakes |
| Update with one click | 0.2.0 on disk, state `Installed`; a check after that starts nothing |
| 0.3.0 already on disk, the release is 0.2.0, and another Datadam has 0.4.0 staged; asked and automatic | `Installed(0.3.0)`, nothing downloaded; the other's staged copy and `previous` are untouched, also after quitting (D39, D40) |
| Clean-up at the start while a newer version is on disk | `work` is removed, `previous` is kept (D35) |

By reading:
- `AlreadyInstalled` at the start leads to one relaunch, not to a loop: the version that starts then is not older than the staged one, so it cleans up.
- The question about open transactions also holds on this path, because it looks at the `Relaunch` job and not at how the install ended.
- `prepare` runs on one thread from `begin` to `clean_up`, which the installer's lock needs.
- Stopping during a download frees the lock with the process and leaves only `work`, which the next start removes. The end-to-end test shows this with a kill while unpacking.

## Can the end-to-end test pass while updating is broken?

Not for the main path:
- 0.2.0 must be on disk with a valid signature, and exactly one process must keep running.
- `.datadam-update` must be gone. That proves the *new* version runs: an older process keeps `previous` while the app on disk is newer.
- Staging and that clean-up both start from a message in the running app, so the event loop must have started in both versions.

What it does not show:
- **Which check stops a damaged zip.** The developer found this too: without the hash check the test still passes, because a later step refuses the zip. That scenario would also pass if every download failed, but the first scenario rules that out. U3's tests cover the hash, and U2's the signature.
- **The real address, HTTPS and GitHub's redirect.** The test uses plain `http` on this Mac.
- **The buttons and `Restart now` in the real window.** QA does those by hand.
- **Without the variable it is skipped and counts as passed.** A green ordinary run says nothing about it.

## What the test leaves on the Mac

I compared these before and after the run, read-only, and found **no difference**: running Datadam processes, Datadam folders in the temporary folder, Datadam items in `~/Library` (Preferences, Caches, HTTPStorages, Saved Application State, Application Support, crash reports), names, dates and sizes in the real config folder, recent apps in the Dock, and the apps macOS knows. I did not watch keychain access.

It does leave its build folder (N6). If the test itself is killed, its clean-up does not run: a Datadam from the temporary folder can then stay open.

## Findings

### N4 from round 2: fixed
Pressing Commit takes back the agreement, and the new test covers it.

### N5, nit: after a panic in `prepare`, every new try says "Another Datadam is updating"
`crates/datadam-infra/src/mac_app.rs`, `take_lock`, with `downloading` in `crates/datadam/src/worker.rs`

- **Input:** `fetch` panics once after `begin`, then the user presses `Try again`.
- **Happens (reproduced):** the thread is gone, but `held` still names it, so every later try gives `Busy` until Datadam is restarted.
- **Should:** the next try works. The developer had asked U3 for this in the round 1 report.
- **Change:** in core's `prepare`, call `clean_up` from a guard that also runs on a panic; it is still on the right thread then.
- **Why it does not block:** it needs a bug that panics, I know of none, and a restart solves it.

### N6, nit: the README does not say that the end-to-end test leaves 1.1 GB
`README.md`, the section on the test; `crates/datadam-release/tests/update_end_to_end.rs`, `Made::new`

`target/tmp/update-end-to-end` stays on purpose, to make the next run faster. One sentence with the folder is enough. Disk space was short on this Mac today.

Standards: no findings. The commits follow the repo's style.

## Merge danger

- **Merging is a two-way door:** `update-key.pub` has no key, so an ordinary build says that updating is not possible.
- **The first release with a key is a one-way door:** installed apps update with the code they have. Do the human's checks from spec 11 (Applications, App Management, keychain) before that, and confirm `RELEASES_URL`.

---

# Round 2 (kept as written)

APPROVE

# Reviewer, U4 round 2 (delta), part 1

- Pin `5fa11282b2bae61e9b11fd6c356110cdc606a42f`, delta `7cf30c5..5fa1128`, judged against D25 and D29 to D32. Own clone, removed afterwards.
- All round 1 findings are fixed. One new nit (N4), which can go along with part 2. **I would merge this.**
- The merge of `main` (`3cbb25d`) has no conflicts and no changes made by hand. The U2 code in it was already approved and I did not review it again.

## Checks

| Check | Result |
|---|---|
| `cargo fmt --all --check` | clean |
| `cargo clippy --locked --workspace --all-targets -- -D warnings` | clean |
| `cargo test --locked -p datadam -p datadam-core -p datadam-infra` | all pass |
| 3 mutations: no question after the relaunch, the check waits on the runtime again, the agreement survives a new run | all caught |

Compiled but not run: the tests of `datadam-mysql`, `datadam-postgres` and `datadam-release`. QA runs the full suite. I did not start the app.

## Round 1 findings

| Finding | Status | Evidence |
|---|---|---|
| S1 | fixed | Own probes: with a new transaction, or a first write still running, when the relaunch answers, the app stays open and asks `Quit`. After Cancel and a commit, `Restart now` quits without starting a second copy |
| S2 | fixed | Own probes: a second transaction in the agreed tab, and one in another tab, are both asked about. Ending the agreement at every new run is stricter than I proposed, and right: it also covers a script that commits and begins again |
| S3 | fixed | The developer's tests drop a real runtime during each job: check and download are not waited for; install, relaunch and clean-up are. Putting the check back on the runtime fails the test |
| N1 | fixed | By reading, and the new test covers both steps |
| N2, N3 | fixed | By reading |
| D25 | done | One `RELEASES_URL`, in core; `envelope.rs` and the README use it |
| D30 | done | A panic while installing or relaunching at the start still opens the app. No Cargo profile sets `panic = "abort"`, so catching it also works in a release build |
| D31 | done | Rule 5 in `ARCHITECTURE.md` and the comment on `SettingsStore` agree |
| D32 | done | Contrast is guarded by a test in both themes. I looked at two of the ten images, the failed strip (light) and the Help menu (dark), and both look right. The human's look-check (D27) still stands |

## New finding

### N4, nit: a commit that is still running does not hold back the restart
`crates/datadam/src/app/transactions.rs`, `end_transaction`; `agreed` in `app/updates.rs`

- **Input:** state `Installed`, a tab with an open transaction. `Restart now`, `Roll back and restart`, then press Commit in that tab while the new version starts. The relaunch answers before the commit does.
- **Happens (reproduced):** the app quits without a question while the commit is still running. Whether the server still commits was not tested.
- **Should:** pressing Commit takes back the agreement to lose this transaction, so the app should wait or ask.
- **Change:** remove the tab from `agreed` in `end_transaction` too, as `query.rs` does for a run, and add a test.
- **Why it does not block:** the user had just agreed to lose exactly this transaction, and the commit must be under way at the moment the relaunch answers.

## Notes, not findings

- **Quitting during a download** can now stop the process in the middle of `stage` or `clean_up`. Spec 6.3 covers what is left in `work`. The end-to-end part should include a quit while unpacking, because a running `ditto` may outlive Datadam for a moment.
- **Two Datadams** can run after the user keeps a transaction; D35 protects `previous` in that case.

Standards: no findings. The commits follow the repo's style, and the looks are in a commit of their own.

---

# Round 1 (kept as written)

CHANGES_REQUESTED

# Reviewer, U4 round 1, part 1 (all but the end-to-end part)

- Baseline `82b3e58`, head `7cf30c540f13bc511f073abe0335125ef6007ba0`. Own clone, removed afterwards.
- Factory blueprint: 1a7fd1d-dirty
- Findings: 0 blockers, 3 should-fix, 3 nits. Two of the should-fixes lose a transaction without asking.

## Checks

| Check | Result |
|---|---|
| `cargo fmt --all --check` | clean |
| `cargo clippy --locked --workspace --all-targets -- -D warnings` | clean |
| `cargo test --locked -p datadam -p datadam-core` | all pass, including the 39 tests in `updates_app.rs` |
| 4 mutations: clean-up removes what is staged, restart does not ask, a failed relaunch quits, `relaunching` stays set | all caught |
| Probes for S1, S2, S3 and N1 | all reproduced; for S3 the wait, not the running app |

Not run: the tests of `datadam-infra`, `datadam-mysql` and `datadam-postgres` (not in the delta; QA runs the full suite), and the app itself. Nobody has checked the looks yet (D27).

## Spec

### S1, should-fix: a transaction opened while the new version starts is rolled back without a question
`crates/datadam/src/app/updates.rs`, `update_relaunched`

- **Input:** state `Installed`, no open transaction. Press `Restart now`. While `RelaunchUpdate` runs, run `UPDATE t SET a = 1 WHERE id = 1` in a SQL tab with manual commit. Then the relaunch answers `Ok`.
- **Happens (reproduced):** the app quits at once. The transaction is open, `confirm_discard` is `None`, and the server rolls it back.
- **Should:** ask first, as `update_installed` already does for the step before (D26, choice 1). The window stays usable during the relaunch. How long `open` takes for a newly installed app was not measured.
- **Change:** on `Ok`, compare the open transactions with what the user agreed to, and ask when there is a new one. The new version already runs then, so this question should lead to quitting (`PendingDiscard::Quit`), not to a second relaunch. Keep that check in one function for both steps.

### S2, should-fix: agreeing to lose one transaction also covers the next one in the same tab
`crates/datadam/src/app/updates.rs`, `agreed: Vec<TabId>`, used in `update_installed`

- **Input:** state `Staged`, tab A has transaction 1. Press `Restart now`, then `Roll back and restart`. While it installs, commit transaction 1 in tab A and run another `UPDATE` there, which opens transaction 2. Then the install answers `Ok`.
- **Happens (reproduced):** no question and straight to the relaunch, after which the app quits and transaction 2 is lost. The user only agreed to lose transaction 1.
- **Should:** ask about transaction 2.
- **Change:** take a tab out of `agreed` when its transaction ends (commit, rollback, or ended by the server). Fix it together with S1, because both use this list.

### S3, should-fix: after quitting, the process can stay for up to about 30 seconds
`crates/datadam/src/worker.rs`, `updating` (for `CheckUpdate` and `PrepareUpdate`); `finish_updates`

- **Input:** start Datadam on a network where the update server does not answer, and quit while the check runs. Or press Update, let the download stall, and quit.
- **Happens:** `updating` uses `spawn_blocking`, and dropping iced's tokio runtime waits for such a call. Probe with iced's own executor and a `latest` that takes 4 s: after `CloseRequested`, dropping the runtime took the remaining 3.7 s. With the limits of spec 6.1 (10 s to connect, 20 s for the first answer, 30 s without data) that is up to about 30 s. `cancel()` does not help: nothing cancels a check, and a stalled download only notices it when its wait ends.
- **Not observed:** what the user sees meanwhile, because I did not start the app. I expect a Datadam that no longer responds, and that opening it again does nothing until the old process is gone.
- **Should:** quitting does not wait for the network. Spec 9.1 cancels the download for exactly this reason; the check at every start has the same problem.
- **Change:** run the check and the download on a thread that the runtime does not wait for (`std::thread` with a oneshot channel for the answer; a panic drops the sender and still counts as failed). Install, relaunch and clean-up must stay as they are, so that quitting does wait for them. A download that stops this way only leaves `work`, which 6.3 already covers. Add a test like the probe.

### N1, nit: the restart question can replace another open question
`crates/datadam/src/app/updates.rs`, `update_installed`

With `Close the tab?` open for a tab with a new transaction, the answer of the install turns that dialog into `Restart Datadam?` (reproduced). Someone about to click `Roll back and close` then clicks `Roll back and restart`. Suggestion: when a question is already open, do not ask. The state is `Installed`, so the strip keeps offering `Restart now`.

### Conformance
- **9.1:** `before_start` runs before iced. `Started` comes as a message. The app relaunches first and only quits when that worked. A failed install or relaunch keeps connections and transactions.
- **9.2:** all strip states, buttons, texts, the Help menu, the reasons for a blocked copy, notes, toasts and the restart dialog match. The strip keeps its place in the layout; the focus tests cover the SQL editor and a dialog.
- **D11, D12, D21, D23, D25** are followed, D25 as far as possible before U2 is merged. **D22:** one fair lock for all jobs that use the folder.
- **No restart or quit without asking for it:** `Relaunch` only follows `Restart now`. Automatic updating only installs on quit or at the start.
- **Stuck states:** none found while the app runs. Every job answers, also after a panic, and `relaunching` is always reset.
- No scope creep. The `NoUpdates` stand-ins were not counted.

## Standards

- **I/O in `App::update`:** all update jobs go through the worker. The one exception is that `follow_update` saves `settings.json` directly. Spec 9.1 asks for that ("saved like connections are now"), so it is not a finding. It does go against invariant 5 in `ARCHITECTURE.md` and the comment on `SettingsStore` ("made off the UI thread"), just as `save_config` already did. The architect may want to write that exception down.
- **N2, nit:** `worker.rs` imports `crate::app::updates` only for `version()`, while the app depends on the worker. Moving `version()` out of `app`, or passing it to `Worker::new`, removes the circle.
- **N3, nit:** in the tests of `worker.rs` the new test sits between two groups of `use` lines. Put the imports together at the top.
- Commits follow the repo's style, explain why, and carry `Refs:`.

## For part 2 and U3, not findings

- Tests with the real adapters should cover quitting with a staged version: `quit` waits for the install, and `codesign` takes part of that time.
- A panic in `install` during `before_start` would stop Datadam from opening, at every start, because there is no worker around it yet. U3's `install` must not panic on a damaged `ready` folder.

## Merge danger

Two-way door for now: the stand-ins block updating, so S1 to S3 cannot reach a user before the real adapters are wired. They should be fixed before that.
