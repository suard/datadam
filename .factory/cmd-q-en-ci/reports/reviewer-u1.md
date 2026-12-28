APPROVE

# Review: U1 of cmd-q-en-ci, quitting on macOS goes through the app (reviewer)

- Factory: 1a7fd1d-dirty. Base 43b4aea, head 00eddc0d099eb6fed5cd9194336d2e3549061114, in my own clone.
- No blockers, 1 should-fix, 4 nits. I would merge this. It merges into main (5038d2d) without conflicts.
- I found no way for a user to lose an open transaction without the question.
- S1 can be a follow-up: it costs time, not data.

## Checks on the pinned commit

| Check | macOS | Linux container (Ubuntu 24.04 arm64, normal user, Rust 1.101.0) |
|---|---|---|
| `cargo test --workspace --locked` | exit 0, `quit_hook` included | exit 0, 552 passed |
| clippy `--workspace --all-targets --locked -- -D warnings` | exit 0 | exit 0 |
| `cargo fmt --all --check` | clean | not run |

So the `cfg` attributes are right: no warning on Linux. `quit_hook` does nothing there.

## Should-fix

**S1. With a server that no longer answers, Cmd+Q and a logout wait 2 seconds for each tab.** `crates/datadam/src/worker.rs:437-439`,
reached from `crates/datadam/src/app/shell.rs:254-263`

- **Input:** five SQL tabs that each ran a statement on one connection, no transaction open. The server stops answering, for example
  because the VPN drops. Then a logout, or Cmd+Q.
- **What happens:** the sessions are closed one after the other, each with a limit of 2 seconds. In my test, with sessions that never
  finish closing, the logout got its answer after 10.0 s. Nothing on the screen says that Datadam is quitting, and another Cmd+Q is
  ignored (`self.quitting`). It looks as if the app no longer quits.
- **What should happen:** the spec says "quits at once" without a transaction, and that a logout may only be held up while it asks.
- **Not new, but new here:** the close button already waited like this. Until now Cmd+Q ended the app at once.
- **Suggestion:** close the sessions of a connection at the same time (`join_all`). Then it is about 2 seconds, however many tabs.

## Nits (do not block)

- **N1** `app/mod.rs:287`: the result of `watch_quitting()` is thrown away. If the hook cannot be added, for example after a winit
  upgrade, Cmd+Q silently loses transactions again. `quit_hook` catches that only on a Mac; CI runs on Linux. Suggestion: one line
  in the app's log when it returns `false` on macOS.
- **N2** `app/shell.rs:268-275`: the test `quitting_waits_for_work_on_the_app_itself` promises that quitting does not cut off work on
  the app on disk. A logout does not keep that promise. Input: click Restart, and log out while the new version is being installed.
  `finish_updates` returns nothing in that state, so the logout is answered at once and macOS ends the process. The damage is small:
  the swap is one atomic step, and `install` is written to cope with a crash. An export that is being written can be cut off the
  same way. Both already happened at a logout before this change. From reading, not tried.
- **N3** `app/shell.rs:255`: `quitting` never goes back to `false`, and the window stays usable during the clean-up. A transaction that
  starts in those seconds ends without a question: a test with a message for a new transaction shows no question, and the logout is
  answered `true`. In the real app this is hard to reach, because the connection is dropped first and the user has to reconnect.
  Suggestion: show "Quitting…" over the window. That also helps with S1.
- **N4** `app/mod.rs:137-138`: `icon_set` and its comment now also decide whether the quit hook is added. Something like `launched` fits better.

## What was asked in particular

| Subject | Result |
|---|---|
| A transaction that ends without the question | Only N3. Before the first `update` the hook is missing, but no transaction can exist then |
| The app can no longer quit | No such path found; S1 is the longest wait I measured. An install has no time limit of its own (`codesign`, disk), and then only Force Quit helps |
| A logout that waits for ever | Only while the question is open, as intended. `release_logout` runs after every message, so it does not matter how the question goes away |
| The Objective-C method | Right. Signature and `Q@:@` match on 64-bit; the function is static, so it always lives long enough; adding checks for the main thread. A second call returns `false` and changes nothing |
| Does macOS really call it? | Yes. `quit_hook` calls the delegate itself, so I also called the real `terminate:` with winit's delegate: the app survived and the message arrived |
| Answering from inside `App::update` | Safe. `replyToApplicationShouldTerminate:` returns first, and only then macOS ends the app, so winit is not re-entered |
| Exactly one answer | Yes: after Cancel, Escape, agreeing, a failing install, and a second request. If another question replaces this one, the logout is cancelled |
| A second logout while one waits | macOS does not ask the app again, so the overwrite in `system_quit` loses nothing. One answer settles it |
| Transactions in several tabs | One question that names the number and lists each tab. If one ends meanwhile, the question stays |
| The message cannot be delivered | macOS then ends the app at once. That happens only before the subscription starts or after the app has stopped, so it is the right choice |

### "Cancel" for Cmd+Q: right

In a small AppKit program without a window, a direct `terminate:` ended the app at once while a "later" was still waiting. That
confirms what dev-1 found. Cmd+Q, the menu item and an ordinary quit event are ignored during a waiting logout, so a user cannot get
there that way. The price, that `osascript` hears "cancelled", is fair.

### The question on top (decision 1): right, keep it

It does change Linux and Windows, so strictly it breaks "nothing changes" there. But it fixes a mistake: the question was drawn under
the delete question and the foreign key pop-up, while Escape already answered it before the delete question. Someone could cancel a
question they could not see. A separate order for each system would be worse. **Please record it in `decisions.md`**, which now says that nothing
changes the spec.

Decisions 2 (come to the front) and 4 (`iced_winit` as a dev-dependency) are fine too.

## Standards

The platform code only turns the request into a message, and the decision is in `App::update` (invariant 5). `ARCHITECTURE.md` has its
line, the commits follow the style of the repo, and the README sentence and "It is installed when you quit" are true.

## Not checked

- I did not start the real app; dev-1 did. The macOS results above come from tests and small programs without a window.
- For QA: installing a waiting version with Cmd+Q in a real, temporary app copy.
- For the human, when convenient:
  1. Open a transaction, choose Log Out, then Cancel in Datadam. The logout should stop, and the transaction should still be there.
  2. Do the same with Quit in the Dock menu.
  3. Open a transaction, open the save dialog of an export, and press Cmd+Q. The question should be visible, or appear once that dialog closes.

**Merge danger:** medium. It touches how the app ends on macOS, and a mistake there shows only on a Mac. Undoing it is one commit.
