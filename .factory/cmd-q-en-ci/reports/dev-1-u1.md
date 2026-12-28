# dev-1, U1: quitting on macOS goes through the app

- **Head: `00eddc0d099eb6fed5cd9194336d2e3549061114`** on `factory/cmd-q-en-ci/u1`, two commits on `43b4aea`, not pushed
- Factory blueprint: 1a7fd1d-dirty
- Checks, on the tree that was then committed unchanged: tests 589/589, plus `quit_hook` (not in that count) · clippy ✓ (no
  warnings in our code) · fmt ✓. Tests that need a database server or the real keychain skip themselves
- The ticket is on `review`, both boxes ticked

## What was done

- `platform.rs`: the hook. It only turns "macOS wants to quit" into `Message::QuitRequested`; at a logout that carries a
  `Logout`, which wants an answer. The decision is in `App::update` (`app/shell.rs`).
- The close button and all ways of macOS share one path. After the clean-up a new `Message::Exit` ends the app, or answers the logout.
- A second request while quitting does nothing. Before, two clicks on the close button also started two installs.
- README: the end-to-end test takes the foreground (Q1). Q2: "It is installed when you quit" is now true for Cmd+Q too.

## Prototype (outside the repo, iced 0.14 with winit 0.30.13)

- **winit panics when the app has another delegate**, so replacing it cannot work. Adding `applicationShouldTerminate:` to winit's own
  delegate class at runtime does work, and all ways in pass there.
- **The answer "later" is dangerous for Cmd+Q:** a second `terminate:` then ended the app at once, without asking. So macOS hears
  "cancel", and Datadam asks and quits by itself. Only a logout, restart or shutdown gets "later". Those are recognized by the
  reason (`why?`) in the quit event.
- During a logout question the window keeps working, and Cmd+Q, the menu and a Dock quit are refused by macOS.

**After an upgrade of winit:** if it answers this question itself, or no longer has a delegate (I expect that from 0.31, not
checked), `watch_quitting` returns `false` and quitting is unsafe again. The test `quit_hook` then fails. It uses the winit
of `iced_winit`, opens no window, and does nothing on Linux, so **only a run on a Mac catches this**: locally or at a release.

## Evidence

| Requirement | Test (`tests/quit_app.rs`) | Real app |
|---|---|---|
| Asks; Cancel keeps the app and the transaction | `cmd_q_asks_about_an_open_transaction` | Cmd+Q, menu bar, Dock-style quit event |
| Quits at once without a transaction, installs first | `cmd_q_without_a_transaction_…` | quits at once; installing not tried |
| Logout: waits only for the question; Cancel cancels, agreeing continues | `cancelling_the_question_…`, `a_logout_goes_on_…`, `a_logout_without_…` | event answered -128 after Cancel, 0 after agreeing |
| Twice, or with a question open | `asking_to_quit_twice_…`, `quitting_twice_…`, `the_question_to_quit_is_above_…` | Cmd+Q twice; Cmd+Q, logout and shutdown together |
| Nothing changes on Linux and Windows | the subscription and the hook exist only on macOS | not built there |

Six of the eight tests failed before the change. The two about plain Cmd+Q passed as soon as the message existed, because the
path of the close button already did the rest.

**Real app:** a debug build with a temporary `HOME`, in the background through a small helper library that sends events inside the
process. The connection had no saved password. After each Cancel the changed row was still locked in the database, so the transaction
was really open. Hidden and minimized windows came back for the question. The front app I looked up during the runs was never Datadam.

## Decisions to look at

1. **The question to quit is now on top of everything**, also of the delete question and the pop-up of a foreign key, and Escape
   answers it first. macOS can ask at any moment, and it could be hidden before. This also holds on Linux and Windows for the close button.
2. **Datadam comes to the front when it has to ask** and macOS wanted the quit. Otherwise a Dock quit of a hidden Datadam seems to do nothing.
3. A program that asks Datadam to quit (`osascript`) hears "cancelled", also when Datadam then quits.
4. New dev-dependency on macOS: `iced_winit`, already in the lock file.

## Not checked

- A real logout, restart or shutdown. I sent the app the same kind of quit event from inside. **For the human, when convenient:** open a
  transaction, choose Log Out, then Cancel in Datadam: the logout stops. A real click on Quit in the Dock is not done either.
- Installing a waiting update with Cmd+Q in the real app: only with fakes.
- Coming to the front for real: the helper blocks that, and I only saw the request.
- Cmd+Q while a macOS save dialog is open.
- A build on Linux. The Docker VM on this Mac did not answer for a while after the sleep. U2's Linux run should include this commit.

## Left behind

Nothing running: the container `dd-dev-1-mariadb` is removed, and the local MariaDB that I used instead is stopped. The helper's source is
in `/private/tmp/claude-501/s/606099015371/scratchpad/quit/helper/helper.m`, in case QA wants it.

# Round 2

- **Head: `15b176d347360092d3268eb5baa3c504f29ea786`** on `factory/cmd-q-en-ci/u1`, new commits only, not pushed
- Checks, on the tree that was then committed unchanged: tests 591/591, plus `quit_hook` · clippy ✓ (no warnings in our code) · fmt ✓
- `main` (`5038d2d`) is merged in `a42363c`, no conflicts; `.github/workflows/ci.yml` is there

| Finding | Commit | Fix |
|---|---|---|
| S1 | `6be0bc4` | The sessions of a connection close at the same time, **and so does the connection itself**: it had its own 2 seconds after the sessions, so `join_all` for the sessions alone would still have taken about 4 seconds. The new test has three tabs and a server that never answers: 8.0 s before, about 2 s now |
| N1 | `15b176d` | On macOS the app's log says "Cmd+Q and logging out will not ask about open transactions; File > Quit does" when the hook cannot be added. The test failed before the fix |
| N4 | `15b176d` | `icon_set` is now `launched`, with a comment that fits |

N2 and N3 are left for later (D5). S1 also makes an ordinary Disconnect from a dead server faster, on every system.

Not checked in this round: the real app, and Linux.
