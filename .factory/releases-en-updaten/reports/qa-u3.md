PASS

# QA of U3, round 2: delta 4f2dece..4978ec6

- Factory: 1a7fd1d-dirty. Verified **4978ec622df4f2c123dee5076e3393acd0c399e4**, own clone, macOS 26 on arm64, throwaway keys.
- Q1, Q2 and Q3 are fixed. **No new findings**, and no human-eyes items for U3. The checks for the human in spec 11 stay open.
- Same method as in round 1. The 0.2.0 stand-in is now built from source at version 0.2.0, because the installer knows its own version (D35).

## Decisions

| Decision | Result |
|---|---|
| D39 (Q1) | Fixed. A has staged; B then fails by a 404, a changed byte, a cut connection, a cancel, a too new macOS version or a program that cannot start. A's staged copy stays the same each time, and A installs it. Also 40 rounds with four others failing or being cancelled around A: A could always install |
| D40 (Q2) | Fixed. B asks only for the update file and downloads no zip. Through core's state machine it ends in `Installed 0.2.0`, and "Restart now" gives a relaunch. When 0.3.0 is out, B installs that |
| D41 (Q3) | Fixed: "Datadam may not change what is in …/.datadam-update" |
| D33 | An update folder with mode 777 or 770, a link, or a file: refused with a message that names it, and left alone. Files behind the link, and behind a `lock` that is a link, are intact |
| D34 | A signed release that needs macOS 99.0, or whose program cannot be executed, is refused with a clear message; app unchanged |
| D35 | The old process's `clean_up` keeps `previous`. After 0.1.0 → 0.2.0 → 0.3.0 without a restart, `previous` is still 0.1.0 |
| D36 | Folder removed during a download: "The download is gone", and the next try in the same process works |
| D28 | `bundle` refuses a library, leaves nothing after a failure, and then works in the same folder. The README line is there |

## Repeated from round 1

| What | Result |
|---|---|
| Normal update | works: started by macOS, with relaunch; staged, killed and installed at the next start; the real Datadam (debug build) replaced while its window is open. Also with umask 000, 002 and 077 |
| 300 random SIGKILLs | 193 hit a running update, 64 of those after the swap. The app was always whole, the next start and update always recovered, nothing left behind |
| Two and four instances, 40 rounds each | one succeeds each time, the others get `Busy` (once `AlreadyInstalled`); `previous` is the old version, and the app was never missing in 8.6 million looks |
| Five installs of one staged version, 30 rounds | exactly one succeeds each time |
| Disk full, 14 levels | 12 times `DiskFull`, app unchanged, nothing left, works once there is space; the other two succeed. Full after staging: `DiskFull`, old app stays |
| HFS+ and a read-only disk | refused, app unchanged |
| Tampering, wrong answers, silence, cancelling, places that cannot be written | as in round 1 |

## Suite

| Check | Result |
|---|---|
| `cargo test --workspace --locked` | 527 passed, 0 failed |
| clippy `--workspace --all-targets -D warnings`, fmt | clean |
| All tests of `datadam-infra`, again | 104 runs, all green: 60 with four at once, 40 with eight at once, 2 on one thread, 2 with umask 000 and 077. No flaky tests found |
| The relaunch test (`DATADAM_TEST_UPDATE=1`) | 3 of 3 |

## Not checked

- The same points as in round 1: `/Applications`, Gatekeeper, real GitHub, database integration tests, a power cut, and `bundle` refusing a test
  build of the real app (U4).
- An update folder that belongs to another user account: I tried modes, links and a file, not a second account.
- Merging with u4: dev-2 tried that, I did not.

---

# Round 1 (4f2dece; verdict then: PASS_WITH_FINDINGS)

PASS_WITH_FINDINGS

# QA of U3: fetching and installing on macOS (round 1)

- Factory: 1a7fd1d-dirty. Verified **4f2deceecfb07324d8787743c40d2e00f47fc0cf**, own clone, macOS 26 on arm64, throwaway keys.
- Later commits on the branch (`d9d98e5`, `72f7ba5`, `5cc1113`) are **not** covered by this verdict.
- No failure damaged the app: after every one it was the whole old or the whole new version. Two low findings, one nit.
- No human-eyes items for U3 itself. The checks for the human in spec 11 stay open.

## Findings

| # | Severity | Where | Input | What happens | Should be |
|---|---|---|---|---|---|
| Q1 | low | `mac_app.rs`, `clean_up`, called by core's `prepare` | Two Datadams. A has staged 0.2.0 and waits. B prepares too, and its download fails (404 for the zip) | B's clean-up removes A's staged copy, as the lock is free by then. A's `install` gives "There is no update ready to install". The app is unchanged, and A can download again | A failed prepare removes only `work`, or what it staged itself |
| Q2 | low, for U4 | `mac_app.rs`, `install`; core `installed` | Two Datadams. A has installed 0.2.0; B still runs 0.1.0 and updates | B downloads everything, then fails with `Install("Version 0.2.0 is already installed")`. By reading: core makes that `Failed` with `installed: None`, so the strip offers "Try again", which fails the same way each time | Offer "Restart now", as D11 does for a version that is on disk |
| Q3 | nit | `mac_app.rs`, `disk_error` | `.datadam-update` exists but is not writable (mode 555) | The message sends the user to App Management, which does not help | Name the folder |

## How

A small stand-in app that uses only the public `GitHubReleases`, `SystemInstaller`, `prepare` and `at_start`. The real release tool
bundled and signed it as 0.1.0 and 0.2.0; a local server gave the files. "Unchanged" for a failed update means the same content,
modes, extended attributes, inodes and modification times.

## Real processes

| Scenario | Result |
|---|---|
| An app started by macOS updates itself (compiled-in address and key) and relaunches | 0.2.0 starts from the same path with the same `HOME`; the old process goes on running |
| The real Datadam 0.1.0 (debug build) is replaced while its window is open | still runs 6 s later; 0.2.0 then starts beside it, macOS reports each version correctly, signature valid. The stand-in did the replacing, because the app is not wired up until U4 |
| Staged, then SIGKILL, then a new start | `at_start` installs, 0.2.0 opens, the next start changes nothing |
| After installing | the old version is whole in `previous`, no quarantine mark; `clean_up` leaves nothing |

## Failures

| Situation | Result |
|---|---|
| **SIGKILL at a random moment**, 300 runs | 136 hit a running update, the others came after it had finished. 64 of the 136 landed between the swap and the second rename. The app was never broken; the next start and update always recovered, and nothing was left behind |
| **Disk full**, APFS image, 14 levels from about 2 to 20 MB free | 12 times `DiskFull`, app unchanged, nothing left, and the update works once there is space. With 14 MB or more it succeeds |
| Disk fills up after staging | `install` gives `DiskFull`, app still the old version |
| HFS+ image / read-only image | "cannot replace an app in one step", app unchanged / `NotWritable` |
| Second instance during a download | `Busy`; its clean-up leaves the first one alone, which then finishes |
| Four complete updates at once, 40 rounds | one succeeds and three get `Busy` each time. The program in the app was looked up 2.7 million times meanwhile and never missing |
| Five installs of one staged version, 30 rounds | exactly one succeeds each time, and `previous` is the old version |
| Folder or app read-only, app locked in Finder | `NotWritable`, unchanged |
| Translocated path / bare program | `Translocated` / `NotBundled`, nothing created |
| App with another name, with spaces, `'` and `é` | updated, name kept |

**Tampering, all refused with the app unchanged:** one changed byte in the zip or the update file, zip too long or too short, update file
too long or too short, another key, a redirect to plain `http` or `file:`, plain `http` to another machine. After staging: program
changed, file added, version in the plist raised, program removed, or the old version put back.

**Server:** 404, 500, connection cut, endless redirects: right error, nothing left. Silence gives up after 30 s, and so does an update file
that drips in. A steady 36 s download works. Cancelling takes at most about 0.1 s, also when the server is silent.

## Suite

| Check | Result |
|---|---|
| `cargo test --workspace --locked` | 509 passed, 0 failed |
| clippy `--workspace --all-targets -D warnings`, fmt | clean |
| `cargo tree -i aws-lc-rs` | not in the tree |
| All tests of `datadam-infra`, again | 103 more runs, all green: 60 with four at once, 40 with eight at once, 3 on one thread. **No flaky tests found** |
| The relaunch test (`DATADAM_TEST_UPDATE=1`) | 3 of 3 |
| `bundle` without `--test` on a program that uses `system()` with a test key and address | refused |

## Not checked

- App Management, Gatekeeper and real translocation: they need `/Applications` or a browser download (spec 11, for the human).
- Real GitHub over HTTPS: my checks used the local server only. dev-2 tried it by hand.
- The database integration tests: skipped, as U3 does not touch the drivers (they ran in U2's round).
- A power cut; a kill does not show whether data reached the disk.
- `bundle` refusing a test build of the real app: it does not use the update adapters until U4. Check it in that round.
- Three of my own first attempts were wrong (cancel too late, a "cut" that only stalled, a bad redirect loop). I repeated them
  properly; the results above are from the repeats.
