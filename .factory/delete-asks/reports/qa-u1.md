PASS_WITH_FINDINGS

# QA of U1: ask before deleting a connection

- Commit: `97c283d87b515375f716a37e9c2152e5f8c8fa8b`, in my own clone. Blueprint `1a7fd1d-dirty`.
- **My earlier finding Q1 is fixed**, on PostgreSQL 17 and MariaDB 11, in the real app.
- 3 findings, all low and all older than this unit. None blocks the merge.
- Checks that only a person can do: 1, at the bottom.

## How I tested

- A release build of the commit with my helper linked in. The helper sends clicks and keys to the app's own window from inside the process,
  and takes the pictures there. Drawn with `ICED_BACKEND=tiny-skia`, not with the graphics card.
- Every test app had its own `HOME`, and looked for updates on a local server only.
- "Lock" below: another session tries `select … for update nowait` on the changed row.
- I did not run the suite, clippy or fmt: the reviewer does.

**The password.** Each temporary `HOME` had its own new keychain, and macOS uses that one when `HOME` points there. The helper
stops the app if its default keychain is any other, and forbids keychain prompts; it never had to stop one. I typed the password in the app's
own form, so Datadam itself saved it. After Cancel and Escape I checked two things:

1. The entry `connection-<id>` is still in that keychain.
2. After a restart, Datadam connects without asking. Both servers require the password, so the saved one was still right.

The real login keychain and the keychain search list are unchanged.

## Results

| What | PostgreSQL | MariaDB |
| --- | --- | --- |
| Delete with one open transaction | asks | asks |
| Cancel, and Escape | connection, password, tab, session and lock all stay | same |
| A click next to the question | nothing happens, the question stays | same |
| Commit after that | saved (`n` = 99), lock free | same |
| Agreeing | lock free 0.38 s after the click was sent, `n` back to 10 | 0.34 s, same |
| After agreeing | connection, password and tabs gone, 0 sessions | same |
| After a restart | the connection does not come back | same |
| Two tabs with a transaction, one without | "2 transactions are still open", two lines in the list | same |
| Escape there | all tabs and both locks stay | same |
| Agreeing there | both locks free; **another connection keeps its own open transaction** | same |
| No transaction: a read, a committed and a rolled back tab | deletes at once | same |
| The first write still runs | asks; Cancel and then Commit work | same |
| Agreeing while it runs | connection gone in 0.4 s, session and lock after 2.9 s, nothing saved | 0.3 s, 2.8 s, same |

**Quitting while this question is open** (Cmd+Q, a logout-style quit event to the app itself, and the close button; both databases):

- The question to quit takes its place. One Cancel, or one Escape, goes back to the window. The connection and the transaction are still there.
- "Roll back and quit" quits and frees the lock. The connection and its password are kept, which is right: the user did not agree to delete.

**A server that stops answering** (MariaDB, paused): agreeing removes the connection in 0.3 s, and the password too. When the server is back, the lock is free.

**The look**, in light and dark: title, text and buttons are clear. A name of 105 characters fits, also in the smallest window (800 × 500).
See finding 2 for the orange text. Pictures: `/Users/suard/Code/datadam/.factory/delete-asks/look/qa-u1/`.

**Version 0.2.1**: `datadam-release check --tag v0.2.1` says "Ready to release 0.2.1". In `Cargo.lock` only our six crates changed.

## The new connection menu and the icons

They work as their spec says, in light and dark:

- **Mouse:** the submenu opens on hover and on click. It stays open when the mouse passes over Quit. A click next to it closes everything.
- **Keyboard:** Down, Right and Enter open it. Left closes only the submenu, Escape closes everything. Enter on a type opens its form.
- **The right form:** each type opens its own form, with its own port and user. I tried all three.
- **The + menu:** shows the three types with their icons, by mouse and keyboard.
- **Smallest window:** the submenu fits.
- **Icons:** My, Ma and Pg are easy to tell apart in the navigator, both menus, the form and the welcome screen. The tooltip gives the full
  name. A long name is cut off, and the lock for read only stays visible.

## Findings

**1. Low, from the new connection menu: a tooltip covers the first line of the menu.**
`crates/datadam/src/ui/navigator.rs:36-44` (the +) and the tooltip on the icon in `connection_rows`.

- Click the +: the tooltip "New connection" stays, on top of the icon of MySQL and part of its name. Right-click a connection on its icon:
  "PostgreSQL" covers part of "New SQL editor".
- It goes away when the mouse moves into the menu. With the keyboard it stays.
- Expected: no tooltip while a menu is open. Pictures: `plus-menu-tooltip.png`, `connection-menu-tooltip.png`.

**2. Low, older: the orange warning is hard to read.**
`caution_note`, `crates/datadam/src/ui/mod.rs:322`, which other questions use as well.

- Measured in my pictures: contrast 2.1 in light and 2.5 in dark. The usual minimum for text is 4.5.
- It is the sentence that says what is lost. Expected: the normal text colour in the orange box, for example.
- The graphics card may mix the box colour a little differently, so the exact numbers can differ.

**3. Low, older: the question has no keyboard way to agree.**
`confirm_discard`, `crates/datadam/src/ui/mod.rs:418`, so also for Disconnect and Quit.

- Tab, Enter and the arrows do nothing; only Escape works. The buttons are not `focus::button`, as those of the connection form are.
- Nothing is lost by it. Expected: Tab reaches both buttons.

**Known, seen in the app:** after Delete there are two messages, "Connection deleted: Pg" and "Disconnected: #1". dev-1 already
reported this. "#1" means nothing to a user. It also appears for a connection that was never open.

**Seen by accident, older:** if `connections.json` cannot be read, the app shows "No connections yet" and says nothing in its log. By the
code the file is kept under another name at the next save, so nothing is lost.

## What went wrong in my own setup

Two rounds do not count, and I repeated both. In the first, each script ran twice on the same test app and two connections had the same id.
In the second, my PostgreSQL statement slept once per row. The results above are from the clean runs.

## Focus and leftovers

- I looked at which app was in front about 6000 times, from the first test app until the end: never a Datadam. No test app crashed.
- The user's own Datadam kept running. Its `connections.json` and `settings.json` are unchanged.
- Removed: my test apps, both containers (`dd-qa-postgres`, `dd-qa-mariadb`), my clone, builds and temporary keychains.
- Left, from earlier tasks: the container `dd-qa-postgres-gone`, small old files in my scratchpad, and three crash reports of 28 December
  in `~/Library/Logs/DiagnosticReports`.

## For the human

1 open check: the question on your own screen, because my pictures were not drawn by the graphics card.

1. Use a test connection, not a real one. Run an `UPDATE`, and do not commit.
2. Right-click the connection > Delete. Is the orange sentence easy enough to read, in light and in dark?
3. Choose Cancel, and then Rollback.
