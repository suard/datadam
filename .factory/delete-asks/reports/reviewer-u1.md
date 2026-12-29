APPROVE

# Review: delete-asks, unit 1 (reviewer, blueprint 1a7fd1d-dirty)

Pinned commit `97c283d87b515375f716a37e9c2152e5f8c8fa8b`, base `b9da331`, in my own clone. I would merge this.
Nothing here blocks. P1 is an older bug of the same kind, outside this spec: it deserves a task of its own.

## Checks I ran myself, on the pin

| Check | Result |
|---|---|
| `cargo fmt --all --check` | clean |
| clippy, macOS and Linux (ubuntu 24.04 container) | exit 0 on both; on macOS only the known note on the dependency `block` |
| `cargo test --workspace --locked`, macOS | 632 passed, 0 failed |
| `cargo test --workspace --locked`, Linux | 594 passed, 0 failed |
| `datadam-release check --tag v0.2.1` | "Ready to release 0.2.1" |
| 6 deliberate mistakes in the new code, one at a time | each caught by the new tests |
| 7 probes in the app with a fake server, and pictures of the question in light and dark | see below |

## Findings

**P1 (existed before, outside this spec). Saving an edited connection throws away its open transaction without a question.**
`crates/datadam/src/app/connections.rs:243-246`
- Input: run an `UPDATE` in a SQL tab of Shop and do not commit. Right-click Shop > Edit, change nothing, Save.
- Happens: Datadam disconnects at once and the transaction is rolled back. The log says only "Connection Shop saved" and
  "Disconnected from Shop".
- Should: ask first, as Disconnect and Delete do.
- This is the only other way I found in which a user's own action ends a session without the question.

**N1 (nit, older text that Delete now shares). The question can say "0 transactions are still open".**
`crates/datadam/src/ui/mod.rs`, `confirm_discard`
- Input: press Commit, and choose Delete before the server has answered. Then the answer comes. The same happens when the connection
  turns out to be closed while the question is open.
- Happens: "⚠ 0 transactions are still open. Their changes are lost unless you commit first.", above an empty list.
- Should: leave out the warning and the list when nothing is open any more. Agreeing is still right: it deletes that connection, and
  the commit was done.

**N2 (nit). A very long name without spaces runs out of the question.**
`crates/datadam/src/ui/mod.rs`, the new line in `confirm_discard`
- Input: a connection whose name is 175 characters without a space.
- Happens: the name is drawn past the edge of the box. The buttons stay in place.
- Should: break inside the name (`Wrapping::WordOrGlyph`). The list of tabs below it already had the same problem.

## The points you asked about

| Point | Judgement |
|---|---|
| Other ways to lose a connection, its tabs or its session | Closing a tab, Disconnect, Delete, Quit and Restart all go through `ask_before_discard`. Saving an edit does not: P1 |
| Transaction ended while the question is open | Agreeing deletes, Cancel keeps everything. Only the text is odd: N1 |
| Connection disconnected while the question is open | Same: agreeing still deletes the right one |
| Connection edited while the question is open | Not possible: the question lies over the window and holds clicks and keys |
| A transaction that began after the question | The text is made again at each redraw, so it is counted and listed. Agreeing does not ask again; Disconnect has the same rule, so this meets spec 3 |
| Can agreeing delete the wrong thing? | No. The question holds the id of the connection, not a place in the list. Agreeing a second time does nothing, and the transaction on the other connection stayed open |
| The question to quit | Replaces this one; after Cancel there, everything is still there |
| The other questions | Not changed: the new line takes no room when it is absent |

## The version commit

- Right, and a commit of its own. `Cargo.lock` changes only the version of our six crates.
- The changelog is true and complete. Since `v0.2.0` users can notice two commits, `41bb66c` and `bea1e88`, and both are in it. The
  others are records and the version itself.
- The README line about when Datadam asks is true. It does not mention saving an edit (P1).

## Seen, not changed by this work

- Deleting a connection while it is still connecting leaves that server connection open until Datadam quits: the answer arrives after the
  delete and `responses.rs` puts the state back.
- dev-1's note is right: after a delete the second message says "Disconnected" with `#<id>`.

## Not checked

The real app and a rollback on a real server. QA does the real app now.
