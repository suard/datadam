APPROVE

# Reviewer, U1 round 3 (delta)

- Pin `82b3e58108fae8b5b3d96dccc1d3680026d85d40`, delta `668ffc7..82b3e58` (one commit, only `usecase/update.rs`), judged against D21 to D23. Own clone, removed afterwards.
- S4 is fixed and there are no new findings. **I would merge this.**

## Checks

| Check | Result |
|---|---|
| `cargo fmt --all --check` | clean |
| `cargo clippy --locked -p datadam-core -p datadam-infra --all-targets -- -D warnings` | clean |
| `cargo test --locked -p datadam-core -p datadam-infra` | 196 + 12 unit tests pass, plus 1 in another test target |

Not run: building, clippy and tests of the other crates, because disk space is short. The delta does not touch them. QA runs the full suite.

## S4: fixed

Own probe: all 8 `UpdateError` variants and `Ok`, for an asked and an automatic download, with automatic updating left as it was and turned off meanwhile.

- **After a cancel:** always `Available`, no message, nothing to save, and the strip shows again. `CleanUp` follows only after `Ok`. A new Update starts with a fresh `Progress` that is not cancelled.
- **Without a cancel:** the results follow spec 5.3 and D8. A real failure still gives `Failed` when asked, and a log line when automatic.

The developer's test now has the `Unreachable` case. Standards: no findings; the commit follows the repo's style.

## Still open for other units

D22 (update jobs one after the other, `clean_up` respects a lock in the same process) and D23 (no `CleanUpUpdate` while a version is installed but not started) are binding for U3 and U4 and are not in this code.

---

# Round 2 (kept as written)

CHANGES_REQUESTED

# Reviewer, U1 round 2 (delta)

- Pin `668ffc7be1bc406fe7db12607a33b4be4f17308d`, delta `fe67e8f..668ffc7`, judged against D11, D12 and D13. Own clone, removed afterwards.
- All round 1 findings are fixed. The fix for D12 adds **one should-fix (S4)**.

## Checks

| Check | Result |
|---|---|
| `cargo fmt --all --check` | clean |
| `cargo clippy --workspace --all-targets --locked -- -D warnings` | clean |
| `cargo test --locked -p datadam-core -p datadam-infra` | 196 + 12 unit tests pass, plus 1 in another test target |
| 5 mutations, including the two that survived round 1 | all caught |

Not run: tests of `datadam`, `datadam-mysql` and `datadam-postgres`. The delta does not touch them; QA runs the full suite.

## New finding

### S4, should-fix: Cancel shows "Updating failed" when the download ends with another error
`crates/datadam-core/src/usecase/update.rs`, `prepared`

- **Input:** the user presses Update, the server stalls, the user presses Cancel, and `fetch` then ends with `Unreachable`. In code: `preparing()`, `cancel()`, `prepared(Err(Unreachable))`. This can really happen: by spec 6.1 `fetch` looks at `is_cancelled` per block, and a stalled download gives no blocks until the 30 s limit ends it.
- **Happens (reproduced):** `Failed { release: Some(0.10.0), error: Unreachable }`, so the strip says that updating failed. An automatic download gives `Available`, but with an extra log line about a failure.
- **Should:** `Available`, without a message. Round 1's code did this: every answer after a cancel became `Cancelled`. In the delta, `cancelled` is only looked at for `Ok(())`. Spec 5.3: "`Cancelled`: always `Available`".
- **Change:** when `cancelled`, always go to `Available`, with `Job::CleanUp` only if the answer was `Ok(())`. Add `Err(offline())` with no job to the cases in `a_cancelled_download_is_offered_again`; that test now has only `Cancelled` and `Ok`.

## Round 1 findings

| Finding | Status | Own evidence |
|---|---|---|
| S1 | fixed | An invalid byte in an ignored value and in an ignored key, a byte order mark, text after the JSON, and mode `000`: each loads as 0 connections and is kept byte for byte. A good file still loads, and nothing is set aside |
| S2, D11 | fixed | After a failed relaunch, in the same run and at the start, with 0.9.5, 0.10.0 and 0.11.0 offered: no check, no change of state, and `restart` gives `Relaunch`. Forgetting the installed version in either place fails tests |
| S3 | fixed | The mutation that survived round 1 now fails two tests |
| N1 | fixed | The mutation that survived round 1 now fails a test |
| N2 | fixed | One read function for both files. `serde` was already in the lock file, and belongs in `datadam-infra` |
| D12 | fixed for its own case, but see S4 | Cancel after staging gives `CleanUp` |

Standards: no findings. Both commits follow the repo's style.

## For U3 and U4, not findings on U1

- **`Job::CleanUp` and a quick second Update.** After the cancel the state is `Available` at once, so `update` (or `set_auto(true)`) can hand out `Prepare` while `CleanUp` still runs (the state machine allows it, probed). The clean-up could then remove the new work or staged copy, or make `begin` say `Busy`. The app on disk is not at risk. U4 should run these jobs one after the other, and U3's `clean_up` must respect a lock held in the same process.
- **`CleanUpUpdate` after `Started` (spec 9.1)** must be skipped when a version is installed but not started (`not_relaunched`). Nothing is staged then, but `previous` holds the only copy of the old version, and the new one has not proven that it starts.

---

# Round 1 (kept as written)

CHANGES_REQUESTED

# Reviewer, U1 round 1: update rules, ports and settings in core

- Baseline `882c012`, head `fe67e8fa218684f13bea70d29aa426c183cf9a24`, contract commit `6de743b` included. Own clone, removed afterwards.
- Factory blueprint: 1a7fd1d-dirty
- Findings: 0 blockers, 2 should-fix in code, 1 should-fix in tests, 2 nits.

## Checks

| Check | Result |
|---|---|
| `cargo fmt --all --check` | clean |
| `cargo clippy --workspace --all-targets --locked -- -D warnings` | clean |
| `cargo test --locked -p datadam-core -p datadam-infra` | 193 + 11 unit tests pass, plus 1 in another test target |
| 11 mutations of the update and connection rules | 9 caught, 2 survive (S3, N1) |
| Probes for S1, S2 | both defects reproduced |

Not run: the tests of `datadam`, `datadam-mysql` and `datadam-postgres`. QA runs the full suite; only stand-ins in `main.rs` changed there. The repo has no CI config to mirror.

## Spec

### S1, should-fix: connections are still lost when the file has invalid UTF-8 in a field Datadam does not know
`crates/datadam-infra/src/config_file.rs:63` (`set_aside_unreadable`) against `:38` (`load`)

- **Input:** `{"connections":[{"id":7,"name":"Shop","driver":"Postgres","host":"h","port":1,"user":"u","note":"caf\xE9"}]}`, where `\xE9` is one raw byte and `note` is an unknown field.
- **Happens (reproduced):** `load` uses `read_to_string`, fails, and gives 0 connections without any message. `save` uses `serde_json::from_slice`, which does not check UTF-8 in ignored values, so it calls the file readable. The save returns `Ok`, nothing is set aside, and the file is now `{"connections": []}`.
- **Should:** spec 7: a file that cannot be read as an `AppConfig` is renamed first. The existing `\xff\xfe` test misses this because that text is not JSON either.
- **Change:** let `load` and `set_aside_unreadable` use one and the same read function (`read_to_string`, then `from_str`), so they cannot disagree. Add this input to `a_file_that_cannot_be_read_survives_a_save`.
- The input is rare, but the loss is complete and silent, and this rule exists to prevent it.

### S2, should-fix: after a failed relaunch, a version equal to or older than the one on disk is accepted
`crates/datadam-core/src/usecase/update.rs`, `relaunch_failed`, `check_now`, `checked`, `restart`

- **Input:** 0.9.0 runs. 0.10.0 is installed, Restart is pressed, and the relaunch fails. The state is `Failed { release: None }`, and the updater no longer knows that 0.10.0 is on disk. The user picks `Check for updates…`.
- **Happens (reproduced in the state machine):**
  - If 0.10.0 was withdrawn and the server offers 0.9.5: `Available(0.9.5)`, then `Prepare`, then `Installed(0.9.5)`. That is a downgrade of the app on disk. `prepare` does not stop it either, because it also compares with the running version.
  - If the server still offers 0.10.0 (the usual case), it is offered, downloaded and installed again. By spec 6.2 the swap then puts 0.10.0 in `previous`, so the 0.9.0 copy that 6.3 promises to keep is gone (by reading; U3 is not built yet). With `auto_update` this needs no further click after the check.
  - `restart` does nothing in this state, so the way out that fits, starting the installed version again, is missing. The user must quit and reopen by hand.
- **Should:** spec 5.3: "An older version is never offered", and `check_now` while installed gives no job and shows the strip again.
- **Change:** keep the installed version after a failed relaunch. For example, let `Failed` say what is on disk; then `check_now` only shows the strip, and `restart` gives `Job::Relaunch` again. Test it with both 0.9.5 and 0.10.0.
- This does not reopen D8. `Failed` without a release and without `Try again` can stay; the consequence for `check_now` was not part of that choice.

### S3, should-fix (test): "any other read error counts as unreadable" is not tested
`crates/datadam-infra/src/config_file.rs:64`

- **Input:** change `Err(e) if e.kind() == ErrorKind::NotFound` to `Err(_)`. All tests still pass, while a `connections.json` that exists but cannot be opened would then be overwritten.
- **Now:** the code is right. A probe with mode `000` was set aside and the save worked.
- **Change:** add that probe as a Unix test: mode `000`, save, and the original bytes are in the file that was set aside.

### N1, nit (test): the last cancel check in `prepare` is not tested
`crates/datadam-core/src/usecase/update.rs`, the final `go_on()` in `steps`. Replacing it with the result of `stage` keeps all tests green. A fake that cancels during `stage` would cover it.

### Conformance
- All rows of 5.3 are implemented and have tests. Exceptions: S2, and the gap in N1.
- "Not newer" is refused in `checked`, `prepare` and `at_start`; turning each `>` or `<=` around fails a test.
- `prepare` cleans up after each failing step, and a broken staged version is tried once.
- 5.1 and 5.2 match the contract. `InvalidVersion`, `UpdateError::details` and `InstallerCall` are small additions that are needed.
- `settings.json`: private, atomic, defaults for missing fields, unknown fields ignored. The format of `connections.json` is pinned by a test.
- No scope creep. D8 and D10 were not counted as findings.

### States the user cannot leave
Apart from S2 I found none in core. `Checking`, `Preparing` and `Installing` end only when the app reports back. **U4 must answer every job, also when the worker task panics**, or the strip and the menu entry stay stuck.

## Standards

No violations of `ARCHITECTURE.md`: core has no I/O, ports use domain types, errors are typed. Commit messages follow the repo's own style, give the reason first and carry `Refs:`; dev-rules ask for that style, so Conventional Commits was not applied.

- **N2, nit (possible Duplicated Code):** `FileSettingsStore::load` and `FileConfigStore::load` have the same body. The shared read function from S1 could live in `private_file.rs` and serve both.

## For the architect and U4, not findings on U1

- `at_start` has the same gap as S2 by design: it installs, `Relaunch` fails, and 9.1 says to start normally. The old version then runs with a fresh `Updater` that does not know the new one is on disk. `StartStep::Relaunch` carries no version, so U4 cannot pass it on. Best decided together with the fix for S2.
- Cancel just after `prepare` returned `Ok` shows `Available`, but the staged copy stays on disk. With `auto_update` on, the next start installs it. The window is very small.

## Merge danger

Two-way door. The updater is not wired up yet. The only live change is `FileConfigStore::save`, which now renames an unreadable file instead of destroying it, so it is safer than before even with S1.
