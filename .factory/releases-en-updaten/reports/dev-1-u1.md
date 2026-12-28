# dev-1, U1: update rules, ports and settings in core

- Head: `fe67e8fa218684f13bea70d29aa426c183cf9a24` on `factory/releases-en-updaten/u1`, not pushed
- Factory blueprint: 1a7fd1d-dirty
- Checks: tests 450/450 · clippy ✓ (no warnings in our code) · fmt ✓. They ran on the tree that was then
  committed unchanged, in three commits. The integration tests that need a server or the real keychain skip
  themselves without their environment variables; I did not run them against those.

## What was done

| Commit | |
|---|---|
| `6de743b` (on main) | contracts: types, `UpdateError`, ports, `Ports`, fakes, blocked stand-ins in `main.rs` |
| `0051869` | `usecase/update.rs`: `Updater`, `prepare`, `at_start`, 38 tests; `UpdateError::details` |
| `19d527d` | `FileSettingsStore`; an unreadable `connections.json` is set aside before a save; README |
| `fe67e8f` | `ARCHITECTURE.md` |

Tests were written first and seen to fail against stubs, except `Progress`, `Settings` defaults and the test that
pins the current `connections.json` format, which passed at once.

## Decisions where the spec is silent

1. **Asked check that fails**: 5.3 wants a log line and `CheckFailed`, but `Next` holds one `say`. It returns
   `CheckFailed(error)`; the app writes the log line from `error.details()`. **U4 must do that.**
2. **Failed relaunch** gives `Failed { release: None }`: there is nothing to download again, so `update` does nothing.
   **U4: leave out `Try again` when there is no release.**
3. **`check_now` during the check at the start** makes that check an asked one, so the user gets an answer.
4. **Automatic updating turned off during an automatic download**: ends in `Available`, not `Staged`, which would
   otherwise still install on quit.
5. **Cancel just as the last step finishes** still counts as cancelled. `prepare` also checks between the steps.
6. **`prepare` refusing a version that is not newer** does not call `clean_up`: nothing was started.
7. Answers that do not fit the current state are ignored.
8. `Release::check` reads "size 1 to 200 MiB" as 1 byte to 200 MiB.
9. `Version`'s parse error is its own small type, `InvalidVersion`.
10. If the name `connections-unreadable-<seconds>.json` is taken, the next free second is used, so an earlier file
    is never replaced.

## For the others

- **U3**: `prepare` calls `clean_up` after a failed `fetch` or `stage`, while this process still holds the lock from
  `begin`. `clean_up` must release that lock and not take it for another Datadam's.
- **U4**: `main.rs` still has the `NoUpdates` stand-in, also for settings: replace that one with
  `FileSettingsStore::system()`. Until then settings are not kept.
- **U4**: a second click on Restart while a relaunch runs gives a second `Relaunch` job; the app should ignore clicks
  until the first one answers.
- `ARCHITECTURE.md` already describes `datadam-release` and the update adapters, which land with U2 and U3.

## Known limit

`FileConfigStore::load` gives an empty list on any read error, as before. If a read fails once and the file is
readable again at the next save, that save still replaces it. The spec's rule covers files that are unreadable at the
time of the save. Closing this needs the app to know that loading failed; I suggest a separate ticket.

## Remains

Nothing in U1.

## Delta after review round 1

- New head: `668ffc7be1bc406fe7db12607a33b4be4f17308d` (two commits on `fe67e8f`), not pushed
- Checks: tests 454/454 · clippy ✓ · fmt ✓, on the tree that was then committed unchanged

| Finding | Commit | What changed |
|---|---|---|
| S1 | `b2490d2` | Loading and the check before a save use one read function. The reviewer's input is a test, seen to fail first |
| S3 | `b2490d2` | Test with a file of mode `000`. The reviewer's mutation now fails two tests |
| N2 | `b2490d2` | The shared function is in `private_file.rs` and serves connections and settings. `serde` is now a direct dependency of `datadam-infra`; it was in the lock file already |
| S2, D11 | `668ffc7` | `State::Failed` has `installed`; `StartStep::Relaunch(Version)`; new constructor `Updater::not_relaunched(current, blocked, settings, installed, error)`. With a version installed, a check gives no job and shows the strip, and Restart relaunches again. Tested with 0.9.5 and 0.10.0, in the same run and at the start |
| D12 | `668ffc7` | Cancel just after staging gives the new `Job::CleanUp` |
| N1 | `668ffc7` | Test that cancels during `stage`, through the new `FakeInstaller::cancel_in_stage`. The reviewer's mutation now fails it |

This replaces decision 2 above: after a failed relaunch the strip offers `Restart now`.
In decision 5, a cancel after staging now also removes the staged copy.
A config file that exists but cannot be opened now also gives a line on stderr when loading.

## Delta after review round 2

- New head: `82b3e58108fae8b5b3d96dccc1d3680026d85d40` (one commit on `668ffc7`), not pushed
- Checks: tests 454/454 · clippy ✓ · fmt ✓, on the tree that was then committed unchanged
- **S4, D21**: after a cancel `prepared` always gives `Available`, without a message, for an asked and for an
  automatic download. `Job::CleanUp` follows only when the answer was `Ok`. The case `Err(Unreachable)` was added to
  `a_cancelled_download_is_offered_again` first and failed as the reviewer described.
- I read the delta against the finding once more: nothing else changes.
