PASS_WITH_FINDINGS

# QA of U4 and milestone M2

- Factory: 1a7fd1d-dirty. Verified **5b9eadfe11a4ef57ff5b06928238ca9352e9970b**, own clone, macOS 26 on arm64, throwaway keys.
- Updating works in the real, optimized app: 0.1.0 → 0.2.0 by the button, automatically, and on quit. After every failure I tried, the app was unchanged and still worked.
- Two low findings (Q1, Q2). Neither blocks the merge.
- **Open for human eyes: 5 items** (H1–H5 below). About 30 minutes, not counting the build.

## Findings

**Q1, low: the end-to-end test takes over the screen, and the README does not say so clearly.**
`crates/datadam-release/tests/update_end_to_end.rs:289` starts Datadam with `open -n`, which puts it in front.
README line 210 says only that it "opens windows by itself".
- Input: run `DATADAM_TEST_UPDATE=1 cargo test -p datadam-release --test update_end_to_end` while someone works on the Mac.
- What happens: Datadam was in front for about 15 seconds during such a run by another agent. What the human types then goes to Datadam.
- Expected: the README says not to type meanwhile, or the test starts Datadam in the background. `open -g` alone may not be enough, because winit also activates the app itself; I did not try that separately.

**Q2, low: "It is installed when you quit" is not true for Cmd+Q.**
`crates/datadam/src/ui/updates.rs:121`.
- Input: an update is ready; quit the way Cmd+Q does (`terminate:`).
- What happens: the app on disk is still 0.1.0. The next start installs 0.2.0 and restarts itself. The close button and File > Quit do install on quit.
- Expected: the text also covers the next start, as the README does.

**About D2 (known, not a new finding).** The spec had only read this in the code; I have now seen it in the real app.
Quitting that way with an open transaction **does not ask, and the change is lost**. The close button does ask.
Cmd+Q is the usual way to quit on macOS, so I advise giving that ticket priority. It would also solve Q2.

## Suite

| Check | Result |
|---|---|
| `cargo test --workspace --locked` | 578 passed, 0 failed |
| clippy `-D warnings`, fmt | clean |
| PostgreSQL 17, own container | 30 of 30 |
| MariaDB 11, own container | 11 of 11 |
| MySQL 8.4, own container | 11 of 11 |
| End-to-end test | 3 of 3 (50.7 s, 29.4 s, 40.5 s) |

Two PostgreSQL runs before the green one failed through my own setup, not the product. The first had 1 failure: my
container accepted any password, so the wrong-password test could not pass. The second had 28: the new container was not ready yet.

## The release steps and the real app

**Method.** Optimized builds made with the README's release steps, a throwaway key and a server on 127.0.0.1, each with its own
temporary HOME and app folder. To leave the mouse, keyboard and focus alone (D43), I linked a small helper library into these
builds and into the end-to-end builds. It keeps the window in the background and clicks inside the process. The source is
unchanged, but **how the app comes to the front is therefore not tested**. During my runs I saw only iTerm in front.

| What | Result |
|---|---|
| `check`, `bundle`, `sign` | work for both versions; zip 9.3 MB |
| `bundle` on the real app with a test address | refused without `--test`, accepted with it. This closes the open point from U2 and U3 |
| Update by the button | strip, What's new, Help menu and progress as in spec 9.2; installed while the app runs, transaction stays open |
| Restart now, open transaction | asks. Cancel: same process, transaction still open. Roll back and restart: 0.2.0 runs, change rolled back, update folder gone, connections unchanged |
| Automatic, then close button or File > Quit | installs on quit and does not restart itself. With the close button, quitting took 0.1 s |
| Ready, open transaction, close button | asks; Cancel keeps it; Roll back and quit installs |
| Zip with a changed byte | refused with a clear strip, app unchanged; Try again with a good zip installs. Automatic: a log line, app unchanged |
| Signed, but not newer | "Datadam is up to date" |
| 404 | "No release has been published yet" |
| Slow download | Cancel removes everything; closing halfway quits at once, app unchanged |
| Settings | defaults: check on, automatic off. Second start on the same day: 0 requests. Check off: 0 requests a day later; on: 1 |
| Automatic turned off again while an update is ready | quitting does not install it |
| Folder that cannot be written; bare program | right text with Copy link; menu item grey |

## Acceptance criteria (task.md)

| # | Criterion | Status | Evidence |
|---|---|---|---|
| 1 | `Datadam.app` with icon and version, packed | met | release steps above; `qa-u2.md` |
| 2 | Release workflow on a `v*` tag | **partly** | its steps ran locally in U2; it has never run on GitHub. Waits for the human (transfer) |
| 3 | Check at start, once a day, menu item, can be turned off | met | requests counted at the server |
| 4 | Notice with version and notes, one click, human picks the restart | met | real app |
| 5 | Automatic, default off, never restarts by itself | met | real app; after Cmd+Q it installs at the next start (Q2) |
| 6 | Wrong signature or not newer refused; current version keeps working | met | real app: changed zip, not newer. Wrong signature: `qa-u3.md` and tests |
| 7 | Open transactions warn before a restart | met | real app, PostgreSQL |
| 8 | Whole path proven locally | met | end-to-end 3 of 3, plus the real app |
| 9 | Self-signed certificate tested | met | architect's test in spec 8: it does not avoid the questions. I did not repeat it; the real questions are H4 |
| 10 | README: install, first open, updating, releasing, key | met | read, and release steps followed; installing for real is H1 and H2 |

## For the human

Spec 11 point 3 is done above, except for real mouse, keyboard and focus (H3). H1, H2 and H4 are the three checks at the end of spec 11; H5 is the look-check (D27).
Please send the answers to the architect.

**Before you start**

| | Do | Undo |
|---|---|---|
| a | Quit Datadam. `cp -Rp ~/Library/Application\ Support/dev.datadam.datadam ~/datadam-config-backup` | see "Afterwards" |
| b | In a terminal: `/Users/suard/Code/datadam/.factory/releases-en-updaten/human-check/prepare.sh`. Wait for "Ready", leave it open. It builds in `~/datadam-check` only | Ctrl+C, then `rm -rf ~/datadam-check` |
| c | `docker run -d --name datadam-check-db -e POSTGRES_PASSWORD=check -p 127.0.0.1:55439:5432 postgres:17-alpine`; after 10 seconds: `docker exec datadam-check-db psql -U postgres -c 'CREATE TABLE t (n int)' -c 'INSERT INTO t VALUES (10)'` | `docker rm -f -v datadam-check-db` |

The test app sees your real connections. **Use only the connection "QA test"** that you make in H2.

**H1. First open (spec 11, check 1)**
1. In a browser, download `http://127.0.0.1:8765/Datadam-0.1.0-macos-arm64.zip`. Unpack it and open Datadam from Downloads.
2. macOS blocks it. System Settings > Privacy & Security > Open Anyway.
3. Choose Help > Check for updates…. **Does the strip say "Move Datadam to your Applications folder…"?**
- Undo: quit Datadam; move the app and the zip in Downloads to the Trash.

**H2. In Applications (check 2)**
1. Quit Datadam. Drag it to Applications with Finder and open it. **Does macOS ask anything again?**
2. Make a PostgreSQL connection "QA test": host 127.0.0.1, port 55439, user and database `postgres`, password `check`, saved. Connect.
3. Run `UPDATE t SET n = 11` and do not commit.
4. Help > Check for updates…, look at What's new, then click Update. **Does macOS show a message about App Management? Does the update still work?**
- Undo: see "Afterwards".

**H3. Restart, with your own mouse and keyboard (spec 11 point 3)**
1. Click Restart now, then Cancel. **Is the transaction still open?**
2. Click Restart now, then Roll back and restart. **Does Datadam come back in front as 0.2.0 (Help menu)?**
3. For the focus: quit Datadam. Put 0.1.0 back: move Datadam in Applications to the Trash, unpack the zip again, drag it to Applications.
   Open it, choose Help > Check for updates…, at once open the new-connection dialog and keep typing in a field.
   **Does typing go on when the strip appears?** It is quick; if the strip came first, quit and try again.
- Undo: close the dialog without saving.

**H4. Keychain (check 3)**
1. Update to 0.2.0 again, restart, and connect "QA test". **How many keychain questions?** Choose Always Allow.
2. Quit, open again, connect. **Does it ask again?**
3. Optional, only if you have a test database on another computer in your network: connect to it. **Does macOS ask about the local network?** 127.0.0.1 does not show this.
- Undo: delete the connection "QA test" in Datadam; that also removes its password from the keychain.

**H5. The look (D27)**
During H1–H4: **are the strip, the notes, the Help menu and the two Updates settings clear and good-looking?**
- Undo: nothing.

**Afterwards**
1. Check that "QA test" is deleted, then quit Datadam.
2. Move Datadam in Applications to the Trash. If it exists: `rm -rf /Applications/.datadam-update`.
3. Put your settings back:
   `cp -p ~/datadam-config-backup/connections.json ~/Library/Application\ Support/dev.datadam.datadam/` and
   `rm -f ~/Library/Application\ Support/dev.datadam.datadam/settings.json` (this file did not exist before).
   Open your own Datadam; if your connections are right, `rm -rf ~/datadam-config-backup`.
4. System Settings > Privacy & Security: under App Management and Local Network, turn Datadam off if it is listed.
5. Undo b and c from the first table.

I tested `prepare.sh` including the update and restart, in a temporary folder with my helper, and the database commands of step c.
The steps in `/Applications`, System Settings and the browser are not tested.

## Not checked

- The workflow on GitHub, a real release, and downloading from GitHub.
- `/Applications`, Gatekeeper, App Management, keychain questions, local network: H1–H4.
- Real mouse, keyboard and focus: H3. Focus in an open dialog is covered by simulator tests only.
- A failed relaunch in the real app: tests only.
- A macOS other than 26.

## Left behind

- `human-check/prepare.sh` next to this folder: on purpose, for the steps above.
- The container `dd-qa-postgres-gone` (26 December, stopped) is from an earlier task. I did not start it this session, so I left it.
- `/Applications` was not touched; the size and date of the real `connections.json` are unchanged.
