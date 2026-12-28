# Decisions after the spec (all `autonomous`)

| # | Question | Choice | Why | Reverse |
|---|---|---|---|---|
| D1 | Self-signed certificate? | No, ad hoc signing | The architect observed that it does not avoid the keychain question (spec 8). The human is told | Move to Developer ID |
| D2 | Cmd+Q seems to skip the transaction warning today | Not in this task; reported to the human as a separate ticket | It exists already and is not needed for updating, because install-at-start covers it | Add a ticket |
| D3 | Units and lane | 4 units, standard lane; the contract commit lands first, then two developers in parallel | The spec's seams; new cross-cutting subsystem | - |
| D4 | QA depth | U1 `suite`; U2, U3, U4 `full` | U1 is rules with unit tests; the others touch what users run | Retag |
| D5 | Milestones | M1: U1-U3 merged, an update installs headless. M2: U4 merged, the whole path; M2 is also the look-check for the human | Smallest slices that show behaviour | - |
| D6 | Little disk space (10 GB free) | Lean builds, one target directory per role, checks before building (see dev-rules) | A full disk would break the human's work too | Drop when there is space |
| D7 | Is the contract commit reviewed? | It lands after green checks and a check against the spec by the orchestrator; the reviewer covers it in U1's round | Parallel work can start; fixes are cheap | - |
| D8 | dev-1's ten choices in U1 where the spec is silent (`reports/dev-1-u1.md`) | Accepted | They follow the spec's intent; the notes for U3 and U4 there are binding | - |
| D9 | U4 starts before U1's review is done | Yes, on a branch from U1's head; U1's fixes are merged in, never rebased | The contract is pinned; saves waiting | - |
| D10 | A read of `connections.json` that fails only once can still lose the list at the next save | Not in this task; follow-up ticket | It exists already and needs the app to know that loading failed | Add a ticket |
| D11 | A relaunch fails after installing (reviewer U1 S2, also in `at_start`) | **Amends spec 5.3 and 9.** The updater remembers the version on disk: `State::Failed` gets `installed: Option<Version>`, `StartStep::Relaunch` becomes `Relaunch(Version)`, and `Updater` can be created with "installed on disk, relaunch failed". While a version is installed: `check_now` gives no job and shows the strip, `restart` gives `Relaunch` again, and nothing that is not newer than the installed version is accepted. The strip then offers `Restart now` instead of `Try again` | Otherwise a downgrade is possible and the kept old version is lost | - |
| D12 | Cancel lands just after staging finished | The staged copy is removed: a new `Job::CleanUp` | "Cancel" must not lead to an install at the next start | - |
| D13 | Reviewer U1: S1, S3, N1, N2 | All to be fixed, with one shared read function | S1 loses connections silently | - |
| D14 | A build with only the test public key passes `bundle` (dev-2, U2) | `bundle` refuses that too unless `--test` is given; made after the open review round | An app shipped with a test key could never update, or would trust the wrong key | - |
| D15 | Order of the gates | Never more than about three roles building at once: U2 goes to reviewer-2 first, then to QA | Disk space (D6) | Drop when there is space |
| D16 | U3 starts before U2's gates close | Yes, on a branch from U2's head; fixes in u1 and u2 are merged in, never rebased | The envelope and key contract is pinned | - |
| D17 | reviewer-2 on U2: S1, S2, N1, N2, N4 | Fix all; for N2 narrow the comment | Small, and S1 and S2 affect every release | - |
| D18 | N3: `bundle` cannot see that a binary has an old version | Accepted; the README's order builds first, and U4's end-to-end test covers the normal path | CI always builds first | Compare a version text in the binary |
| D19 | A1: a pushed `v*` tag can reach the key | README's "Once" steps get: a required reviewer (the owner) on the environment `release`, and a tag ruleset for `v*` | Adds the human's approval before the key is used | - |
| D20 | A2: replacing the key | README: list both keys, keep signing with the old key for at least one release that everybody installs; who skips it downloads by hand once | The app looks at the latest release only | - |
| D21 | Reviewer U1 round 2, S4 | Fix as proposed: after a cancel always `Available`, with `CleanUp` only when staging had succeeded | A cancel is not a failure | - |
| D22 | Update jobs overlapping | U4 runs update jobs strictly one after the other; U3's `clean_up` respects a lock held in the same process | Otherwise a clean-up can remove a newer download | - |
| D23 | `CleanUpUpdate` after the start | Skipped while a version is installed but not started | `previous` is then the only copy of the old version | - |
| D24 | Disk space | The human approved removing `target/debug` in the main checkout (2026-12-28); 33 GB free afterwards. The 4 GB rule stays, D15's limit of three builders is dropped | - | - |
| D25 | Where does the releases address live? | One constant in `datadam_core::domain::update`; `envelope.rs` and the README point to it (done when U2 is merged into u4) | The app and the updater need the same address | - |
| D26 | dev-1's five choices in U4 where the spec is silent (`reports/dev-1-u4.md`) | Accepted | They are the careful option each time | - |
| D27 | Look-check for the human | Moved forward: rendered images of the strip and the Help menu before U4 lands; trying the real app stays at M2 | Comments are cheaper now | - |
| D28 | QA's findings Q1 to Q3 on U2 | U2 lands; the three small fixes go into u3 as one separate commit | None blocks, and dev-2 is working in the same area | - |
| D29 | Reviewer U4 part 1: S1, S2, S3, N1, N2, N3 | Fix all, along the proposed lines | S1 and S2 lose a transaction without asking | - |
| D30 | A panic while installing at the start | Caught in `before_start`: Datadam then starts normally and says that the update failed | Otherwise a damaged folder could keep the app from ever opening | - |
| D31 | Saving `settings.json` directly from `update` | Accepted, the same as `save_config`; `ARCHITECTURE.md` names both as the exception | A small local write; spec 9.1 asks for it | Move both to the worker |
| D32 | Looks of the strip (dev-1's `look/notes.md`) | Fix points 1 to 5 and the contrast of the keychain line: a light accent tint and a line under the menu bar, a warning colour for Failed, visible button borders and progress rail, menu labels lined up. Use the existing colours of `ui/style.rs`. The other small points stay | A notice that is easy to miss does not do its job. The human sees the images and can still object | Revert that one commit |
| D33 | reviewer-2 on U3: S1 (folder made by someone else, or a link) | Fix as proposed: mode 0700, a real folder of the current user, not writable by others, checked without following links before every use; `lock` opened without following links or truncating. Otherwise an error, and nothing is touched | Another user of the Mac must not be able to plant an app or have files deleted | - |
| D34 | S2 (update needs a newer macOS), N1 to N3 | Fix all. **Amends spec 6.2:** `check` refuses a `LSMinimumSystemVersion` above the running system, with an `Install` error that names the version needed, and a program that cannot be executed | Installed apps update with the code they have, so this must be in the first release | - |
| D35 | A1 (a second Datadam removes `previous`) | `clean_up` keeps `previous` while the app on disk is newer than the running one | Same promise as D23, now across processes | - |
| D36 | reviewer-2 U3 round 2: N4, N5 | Both fixed in u3 now, checked in QA's delta | A stuck lock until a restart is annoying, and the fix is small | - |
| D37 | Reviewer U4 round 2: N4 | Fixed in part 2 | Small, and it is about not losing work | - |
| D38 | Part 2 of U4 starts before QA of U3 closes | Yes, on 72f7ba5 (approved); later U3 commits are merged in, and U3 still lands first | The adapters' contract is settled | - |
| D39 | QA U3 Q1 (a failed prepare removes another Datadam's staged copy) | A clean-up after a failed prepare removes only `work` and what that prepare staged itself; the other uses of `clean_up` stay as they are | Two Datadams must not undo each other's work | - |
| D40 | Q2 (the new version is already on disk) | A typed `UpdateError::AlreadyInstalled(Version)`, given by `begin` before anything is downloaded, and by `install`. Core turns it into `Installed`, so the strip offers `Restart now` | No useless download, and no "Try again" that can never work | - |
| D41 | Q3 (folder not writable) | The message names the folder | Small | - |
| D42 | reviewer-2 U3 round 3: N6 (a kill between two steps, a second old Datadam that cleans up, and a new version that does not start) | Follow-up, not now | Three rare things at once, and the app on disk stays whole | Add a ticket |
| D43 | How does QA test the real window? | Without taking over the human's mouse, keyboard or focus; what that rules out goes on the human's list | The human is working on this Mac | - |
| D44 | Docs' 15 findings (`reports/docs.md`) | Apply all, also the shorter "Rules for contributors" | 1 to 4 would mislead users or the owner; the rest is small | Revert that commit |
| D45 | Reviewer U4 round 3: N5 (a panic keeps the update lock) and N6 (1.1 GB test folder not mentioned) | Fix both now | Small, and N5 must be in the first release | - |
| D46 | QA U4 Q1 (the end-to-end test comes to the front) and Q2 ("installed when you quit" is not true for Cmd+Q) | Both go into the Cmd+Q ticket, the advised next task | Fixing Cmd+Q makes the text true; D2's loss of a transaction is now seen in the real app | - |
| D47 | QA tested 5b9eadf, main is 0347c87 | Accepted without another QA round | The delta is one guard and texts, approved by the reviewer; the full suite is green on main, and dev-1 ran the end-to-end test on the same code | - |
| D48 | What is committed from `.factory/` | This task's folder without the PNG files. The kickoff record, `task.md`, `rules.md` and `github.toml` stay local | The repo becomes public; the kickoff record has details about the organisation | Add them |
| D49 | The repo name | `suard/datadam`, a new private repo (chosen by the human after closeout); `RELEASES_URL`, its test and the README follow | - | One constant |
