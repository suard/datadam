PASS_WITH_FINDINGS

# QA of U1: quitting on macOS goes through the app

- Factory: 1a7fd1d-dirty. Verified **15b176d347360092d3268eb5baa3c504f29ea786**, own clone, macOS 26 on arm64.
- **U1 does what the spec asks.** In the real app, no way of quitting lost an open transaction without the question.
- Three findings, none blocks this merge. **Q1 and Q2 are older than U1, but they too can cost someone an open transaction.**
- **Open for human eyes: 4 items**, see "For the human".

## Findings

**Q1, medium, not from U1: deleting a connection throws away its open transaction without asking.**
`crates/datadam/src/app/actions.rs:21-34`
- Input: run an `UPDATE` with manual commit, do not commit. Right-click the connection > Delete.
- What happens: the connection, its tabs and the transaction are gone at once. The lock on the server is released, the change is lost.
- Expected: the same question as Disconnect, a few lines below it, which does call `ask_before_discard`. Delete also asks nothing without
  a transaction, and it sits right below Edit… in the menu.
- Advice: a follow-up ticket with priority. It is the same kind of loss that U1 repairs.

**Q2, low, not from U1: a click in a password field can crash Datadam.**
iced_widget 0.14.2, `src/text_input.rs:1656`, used in `crates/datadam/src/ui/mod.rs:239` and `ui/connection_dialog.rs:243`
- Input: type in a password field and click in it before the window has processed the letter.
- What happens: `end byte index 1 is not a char boundary; it is inside '•'`, and the app is gone, with every open transaction.
  After a letter the field still holds the layout of the plain text, while the click looks in the text of dots.
- It happened 3 times, each time with a letter and a click from my helper almost together. With 0.4 s between them it did not happen: 6 of 6
  fine. So a person will rarely meet it; most likely when the app is busy.
- Expected: no crash. The cause is in iced: report it there, or see whether a newer version has fixed it.

**Q3, nit: quitting during a running query takes 2 seconds, and nothing shows that Datadam is quitting.**
`crates/datadam/src/worker.rs:440-443`
- Input: no transaction, `select sleep(25)` is running, Cmd+Q.
- What happens: the app is gone after 2.10 s; the query keeps running on the server. The spec says "quits at once". Before U1, Cmd+Q did not wait.
- Expected: no wait, or a "Quitting…" as the reviewer suggested in N3.

## Results in the real app

"Every way" is: Cmd+Q, Quit in the menu bar, a quit event as the Dock sends it, and the same event with the reason logout or shutdown.
"Locked" means that another session on the server could not lock the changed row.

| # | What | PostgreSQL 17 | MariaDB 11 |
|---|---|---|---|
| 1 | Open transaction, every way: asks | yes, 5 of 5 | yes, 5 of 5 |
| 1 | Cancel, every way: same process, row still locked | yes, 5 of 5 | yes, 5 of 5 |
| 1 | After all those Cancels, Commit still works | yes | yes |
| 1 | Agreeing, every way: app gone, row free, old value, no sessions left | 5 of 5, 0.31–0.37 s | 5 of 5, 0.30–0.37 s |
| 1 | Hidden or minimized, Dock-style event: window comes back with the question | yes | yes |
| 2 | No transaction, two sessions open, every way | 5 of 5, 0.09–0.15 s | not separately |
| 5 | Server stops answering (container paused), 5 tabs, no transaction | 2.10 s | 2.11 s |
| 5 | The same with one transaction, logout, after agreeing | 2.35 s | 2.36 s |
| 5 | Server answers again: row free, old value, no sessions | yes | yes |
| 6 | Disconnect with an open transaction and a second tab: row free | after 0.30 s | after 0.40 s |
| 6 | After that: old value, 0 sessions, app keeps running | yes | yes |

A logout or shutdown got its answer only after the question: "cancelled" (-128) after Cancel, success after agreeing.

**3. A waiting update** (0.1.0 → 0.2.0, temporary app copy, throwaway key, server on this Mac)
- Cmd+Q, menu bar, Dock-style event and logout: 0.2.0 is on disk, byte for byte, when the app is gone (about 0.1 s). It does not restart by itself.
- The next start (tried once) runs 0.2.0 and cleans up. The connections are unchanged.
- With an open transaction: asks; Cancel leaves 0.1.0 and the transaction; agreeing rolls back and installs 0.2.0.
- So "It is installed when you quit" is now true for Cmd+Q (QA U4 Q2).

**4. Twice, and with something else open**
- Cmd+Q twice and five times, logout then Cmd+Q, Cmd+Q then logout, logout twice then shutdown, and Dock, menu bar, close button and logout
  together: one question each time, and one Cancel is enough. Every waiting logout got an answer.
- Escape cancels too, also a logout. Cmd+Q again after agreeing does no harm.
- The question is on top of: the File menu, New connection, Export, the foreign key pop-up and Delete row. After Cancel that dialog is still
  there. The questions for Disconnect and Close tab are replaced by the one for quitting; after Cancel both are gone and the transaction is still open.
- Two transactions in two tabs: one question that lists both; agreeing rolls back both.
- A change that still waits for a lock also counts as a transaction: it asks.
- **Save dialog of an export:** macOS does not let the app quit while it is open. All four ways I tried did nothing, a logout was cancelled, and
  the transaction stayed open. After closing it, Cmd+Q asks as usual. This is normal macOS behaviour, not a finding. I used an empty
  stand-in for the dialog, with the "do not quit" setting that I read from the real one.

## Suite

| Check | Result |
|---|---|
| `cargo test --workspace --locked` | 591 passed, 0 failed, and `quit_hook` ok |
| clippy `--workspace --all-targets --locked -- -D warnings`, fmt | clean |
| Integration tests | PostgreSQL 17: 30 of 30. MariaDB 11: 11 of 11 |

## How I tested

- Optimized app builds, made with the release steps, with a temporary `HOME`. A small helper library, linked into these builds only, clicks and
  types inside the process, sends the quit events to that process itself, and keeps the window in the background. The source is unchanged.
- The Mac was locked for part of the time, and then macOS draws no windows. So I used iced's software renderer and took the pictures inside the app.
- I looked at pictures of every dialog above, and checked locks and values on the server.

**Two things that may have disturbed the user:**
- **At 18:21:32 one of my test apps was in front for 8 seconds.** It had the stand-in save dialog open, and my last command was 2 seconds
  earlier. I do not know the cause. A later run of the same test did not come to the front.
- A macOS message (`UserNotificationCenter`) was in front at some moment, probably "Datadam quit unexpectedly" from the crashes of Q2.

## For the human

Use a test database, not a real one. Save your work in other apps before 1.
1. **A real logout.** Change a row without committing, then Apple menu > Log Out. Datadam should come to the front and ask. Choose Cancel: does
   the logout stop, and is "Uncommitted: 1" still there? Undo: Rollback.
2. **The real Dock.** Hide Datadam (Cmd+H) with an open transaction, right-click its icon in the Dock > Quit. Does it come to the front with the
   question? My helper blocked coming to the front, so I saw only the request. Undo: Cancel, then Rollback.
3. **A real key press.** The same with Cmd+Q on your own keyboard, also while typing in the SQL editor. Undo: the same.
4. **The real save dialog.** With an open transaction: Export… > Save…, then Cmd+Q. Nothing should happen, or at most a beep. Cancel the
   dialog and press Cmd+Q again: now it should ask. Undo: Cancel, then Rollback.

## Not checked

- A real logout, restart or shutdown, the real Dock, keyboard and save dialog: see above.
- Quitting while an update is being installed or an export is being written (N2), and a transaction that starts during the clean-up (N3): D5.
- The password prompt under the question, transactions on two different connections, and MySQL.
- The end-to-end update test (`DATADAM_TEST_UPDATE=1`), because it takes the foreground. Part 3 covers that path for quitting.
- Linux and Windows. The reviewer ran the suite on Linux, at 00eddc0.

## Left behind

- Three crash reports from Q2: `~/Library/Logs/DiagnosticReports/datadam-2026-12-28-1815*.ips` and `…-1816*.ips`. They may be deleted.
- Nothing of mine is running. My containers, clone and builds are removed. `dd-qa-postgres-gone` (26 December) is from an earlier task; I left it.
- The size and date of the real `connections.json` are unchanged, and I did not use `/Applications`.
