# dev-1, U4: updating in the app

- Head: `7cf30c540f13bc511f073abe0335125ef6007ba0` on `factory/releases-en-updaten/u4`, not pushed. Holds U1 at `82b3e58`
- Factory blueprint: 1a7fd1d-dirty
- Status: everything that does not need U3 is done. The end-to-end test is not started, so the ticket stays `working`
- Checks: tests 494/494 · clippy ✓ (no warnings in our code) · fmt ✓, on the tree that was then committed unchanged.
  Integration tests that need a server or the real keychain skip themselves; I did not run them against those

## What was done

- `app/updates.rs`, `ui/updates.rs`: the strip, the Help menu, What's new, toasts, log lines, Restart.
- `worker.rs`: requests for check, prepare, install, relaunch and clean-up.
- `main.rs`: `before_start` runs before the window opens; settings now come from `FileSettingsStore`.
- README: installing and first open, updating, the keychain question, going back to the previous version.
- `tests/updates_app.rs`: 39 tests, plus one in `worker.rs`.

| Decision | How |
|---|---|
| D11 | After a failed relaunch the strip offers `Restart now`, in the same run and after a start |
| D12 | `Job::CleanUp` removes the staged copy too |
| D22 | Prepare, install, relaunch and clean-up wait for each other in a fair queue. The test fails without it |
| D23 | No clean-up and no check after a start at which the new version did not open |
| Every job gets an answer | A panic counts as a failure: "Something went wrong in Datadam". Tested for all jobs |

## How far the tests go

Most app tests were written together with the code, not seen to fail first. To make up for that I broke five rules on
purpose: installing on quit, asking about a transaction opened during the install, staying open after a failed
relaunch, no clean-up when the new version did not open, and the strip's fixed place in the layout. Four were caught at once. The fifth was not, and a better test
then **found a real bug**: the SQL editor lost its focus when the strip appeared. That is fixed (last commit).

Nobody has looked at the strip and the menu on a screen yet: the tests check texts, buttons and that nothing is cut
off in the smallest window, not how it looks. I did not start the app, because it would use the real config.

## Decisions where the spec is silent

1. A transaction opened while the new version installs was not part of the question, so the app asks again before it
   restarts.
2. The check at the start waits for the clean-up, because both can lead to use of the same folder.
3. A staged version that fails to install at the start gives a toast, "Could not install the update", and a log line.
4. While a restart runs, `Restart now` is greyed out; after Cancel, so is `Cancel`.
5. The menu entries of a blocked copy are greyed out, and a click on them closes the menu, as in the other menus.

## For the others

- **Releases address**: the app needs it for `Copy link`, so `RELEASES_URL` is now in `datadam_core::domain::update`.
  U2 has the same text in `envelope.rs`. To keep one constant, that one should use core's, and step 1 of "Releasing" in
  the README should then point to core.
- **README, "Releasing"** comes from U2, with D19 and D20. I left that part out here.
- **U3**: `main.rs` still has the `NoUpdates` stand-in for the release source and the installer. I replace it when U3's
  `system()` constructors are there.
- **U3**: after a panic between `begin` and `stage` the lock must not stay taken, or every new try says `Busy`.

## What remains

1. Merge U2 and U3, wire the real adapters in `main.rs`, one constant for the address.
2. The end-to-end test of spec 11 (automatic from 0.1.0 to 0.2.0; one changed byte in the zip).
3. Ticket boxes still open: "Update automatically" (installing on quit and at the start is tested with fakes only), the
   end-to-end test, and the README until its release part is merged.

---

# Delta after review round 1

- **Head: `5fa11282b2bae61e9b11fd6c356110cdc606a42f`** on `factory/releases-en-updaten/u4`, not pushed
- Factory blueprint: 1a7fd1d-dirty
- Checks: tests 530/530 · clippy ✓ (no warnings in our code) · fmt ✓, on the tree that was then committed unchanged.
  Tests that need a database server or the real keychain skip themselves
- Merged: `main` (U2 at `6d09506`), no conflicts. U3 is not merged

| Commit | What |
|---|---|
| `3cbb25d` | Merge of `main` |
| `7468613` | D25: one `RELEASES_URL`, in core; `envelope.rs` and README "Releasing" step 1 use it |
| `e9e2699` | S1, S2, S3, N1, N2, N3, D30, D31 |
| `5fa1128` | D32, on its own so that it can be reverted |

| Finding | Fix |
|---|---|
| S1 | One check, `held_back`, after the install and after the relaunch. After the relaunch the question is about quitting. If the user keeps the transaction, `Restart now` only quits and starts no second copy |
| S2 | **Differs from the proposal, and is stricter:** any new run in a tab ends the agreement for it, not only the end of its transaction. A script like `COMMIT; BEGIN; UPDATE …` ends one transaction and opens the next in a single run, which the app sees as open throughout. The cost: a `SELECT` in that tab during the restart also asks again |
| S3 | Check and download run on a thread of their own that quitting does not wait for. Install, relaunch and clean-up are still waited for. Tests for both |
| N1 | An open question is never replaced; the strip keeps offering `Restart now` |
| N2, N3 | `version()` is in `lib.rs`; the imports in the `worker.rs` tests are together |
| D30 | A panic while installing at the start: clean-up, then a normal start with "Could not install the update". A panic while opening the new version counts as a failed relaunch (D11, D23) |
| D31 | `ARCHITECTURE.md` rule 5 names both exceptions; the comment on `SettingsStore` agrees |
| D32 | See `look/notes.md`. All popup menus are 20 px wider, because of the check mark column |

Tests first: the tests for S1, S2, S3, N1 and D30 (installing) failed before the fix. The one for a panic in the
relaunch came after it, and so did those for D32, except the one for text that wraps in a menu. Four rules broken on
purpose were all caught: the agreement after a new run, the second copy, the replaced question, the menu labels.

Good to know: when the user keeps a transaction after the new version has started, two Datadams run until they quit
the old one. The strip then still says "Restart to use it"; the spec has no text for this.

Remains: U3 and the real adapters in `main.rs`, the end-to-end test, and the ticket boxes for those.

# Part 2

- **Head: `5b9eadfe11a4ef57ff5b06928238ca9352e9970b`** on `factory/releases-en-updaten/u4`, not pushed
- Factory blueprint: 1a7fd1d-dirty
- Checks on this merged head: tests 578/578 · clippy ✓ (no warnings in our code) · fmt ✓ · end-to-end test ✓ (38 s).
  Tests that need a database server or the real keychain skip themselves
- Merged: `factory/releases-en-updaten/u3` at `5cc1113`, later at `4978ec6` (D39 to D41). No conflicts

| Commit | What |
|---|---|
| `bc37294` | Merge of u3 at `5cc1113` |
| `0ce6cfe` | N4 (D37): pressing Commit ends the agreement to lose that transaction. The test failed before the fix |
| `b1ee2dc` | `GitHubReleases::system()` and `SystemInstaller::system()` in `main.rs`; `NoUpdates` is gone |
| `da2fae4` | The end-to-end test, its README text, and the updating ports in the README's architecture part |
| `6d78cbb` | Updating in `CHANGELOG.md` and in the description of `datadam-infra` |
| `5b9eadf` | Merge of u3 at `4978ec6` |

## End-to-end test

`DATADAM_TEST_UPDATE=1 cargo test -p datadam-release --test update_end_to_end`

It builds the real app and release tool as 0.1.0 and 0.2.0 from a copy of the source, with a throwaway key and a server
on 127.0.0.1, and starts the app with `open -n --env HOME=<temporary>`.

| Scenario | What the test sees |
|---|---|
| Automatic | 0.1.0 stages 0.2.0 and stays as it is; after stop and start 0.2.0 is in place, signature valid, one process, `.datadam-update` gone, `connections.json` unchanged |
| One changed byte in the zip | the download is removed; 0.1.0 keeps running, also after a new start; the app is byte for byte the same |
| Quit while unpacking | killed after 0.9 of 85 MB was unpacked (3.9 MB in another run); the next start of 0.1.0 works and cleans up; a day later the update goes through |

Rules broken on purpose, before the last merge:

- `clean_up` leaves `work`: caught.
- **No SHA-256 check: not caught.** The app still refused the damaged zip, in a later step. So this test shows
  that a damaged zip is not installed, not that the hash check is what stops it. U3's own tests cover the hash.

My first version of the third scenario quit before anything had been unpacked. It now waits for the first bytes.

## `bundle` and test builds

By hand, with `--release` builds of the real app at `b1ee2dc` and a tool built without the variables:

| App built with | Result |
|---|---|
| neither variable | accepted |
| only `DATADAM_UPDATE_URL` | refused, no output folder |
| only `DATADAM_UPDATE_PUBLIC_KEY` | refused, no output folder |

The end-to-end test also checks that a debug build with both is refused.

## Safety

- The app only ran from temporary folders with a temporary `HOME`, whose one connection has `save_password: false`. Processes
  were stopped by id, and none is left. I did not watch keychain access itself.
- Nothing about Datadam appeared in the real `~/Library/Preferences`, `Caches`, `HTTPStorages` or `Saved Application State`.
  The date of the real config folder is still 22 December.
- The test removes its temporary apps from the list of apps macOS knows. That list still has temporary `Datadam.app` copies from
  other sessions' scratchpads and from `datadam-infra` tests. They are not mine, so I left them.

## Not covered

- The end-to-end test stops the app by process id, so it installs at the next start. Installing on a normal quit is
  tested only in the simulator, with fakes.
- The buttons in the real window (Update, notes, Restart now with an open transaction) are for QA, spec 11 point 3.
- `/Applications`, the App Management message, and the keychain question after an update are for the human.
- Real GitHub: `update-key.pub` has no key yet, so an ordinary build says updating is not possible.

# Part 3

- **Head: `0347c8700174b98a327176ead787cceb3d105415`** on `factory/releases-en-updaten/u4`, two commits on `5b9eadf`, not pushed
- Factory blueprint: 1a7fd1d-dirty
- Checks: tests 580/580 · clippy ✓ (no warnings in our code) · fmt ✓ · end-to-end test ✓ (55 s, quit after 1.8 of 85 MB).
  They ran with all changes in place; after that I only rewrapped lines in `README.md` and `ARCHITECTURE.md`.
  Tests that need a database server or the real keychain skip themselves

| Commit | What |
|---|---|
| `f34cae6` | N5 (D45): core's `prepare` cleans up from a guard, also on a panic, on the thread that began |
| `0347c87` | Docs' 15 findings (D44) and N6 (D45) |

**N5, tests first.** One test in core with fakes, and the reviewer's scenario with the real `MacInstaller`. Without the
guard the first misses the clean-up, and the second gives `Busy` at the next try. A panic inside `begin` itself is
still not cleaned up: at that point the folder can belong to another Datadam.

**Docs' texts** are used as written, except for line breaks and these two:

- **Finding 1:** the text gave 28 December 2026 as the date of the first release. That is the date of the change that
  keeps unreadable files, and the release has not been made yet. It now says "Builds of the source from before 28 December
  2026". The report named no new place for it, so it is now under "Updating", after the line on the settings files.
- **Finding 14:** "Those for updating always run" is not true for one test: the one in `mac_app.rs` that starts an app
  needs `DATADAM_TEST_UPDATE`. I added that sentence.

I did not check the texts on Gatekeeper and GitHub (findings 2 and 6) myself; docs names the sources.
