# dev-1, delete-asks TICKET-1, U1

- Blueprint: `1a7fd1d-dirty`
- Branch: `factory/delete-asks/u1`, from main `b9da331`
- Head: `97c283d87b515375f716a37e9c2152e5f8c8fa8b`

| Commit | What |
| --- | --- |
| `bea1e886ee473ef8d0d71be6dc48a425d312cd83` | Ask before deleting a connection rolls back a transaction |
| `97c283d87b515375f716a37e9c2152e5f8c8fa8b` | Prepare version 0.2.1 (`CHANGELOG.md`, `Cargo.toml`, and our six crates in `Cargo.lock`) |

## Text of the question

> **Delete the connection?**
>
> The connection Shop is deleted and its tabs are closed.
>
> ⚠ A transaction is still open. Its changes are lost unless you commit first.
>
> SQL: Shop · 1 statement
>
> [Roll back and delete] [Cancel]

With more than one: "⚠ 2 transactions are still open. Their changes are lost unless you commit first.", and a line per tab.
The warning, the list and the buttons are those of Disconnect; only the title, the first line and the button text are new.

## Text of the changelog

```
## 0.2.1

Deleting a connection is safer, and Datadam finds new versions sooner.

- Deleting a connection with an open transaction asks first, as disconnecting already did.
- Datadam looks for a new version every time it starts, and once a day while it stays open.
```

## Requirements and tests

The tests are in the new `crates/datadam/tests/delete_connection_app.rs`. The real worker runs in them, on a fake server, with
saved connections and passwords in memory.

| # | Test |
| --- | --- |
| 1 | `deleting_with_an_open_transaction_asks_first`, `the_question_counts_the_transactions_of_all_its_tabs`, `a_first_write_that_still_runs_asks_too` |
| 2 | `cancel_and_escape_keep_everything_and_commit_still_works` |
| 3 | `agreeing_rolls_back_and_deletes` |
| 4 | `deleting_without_an_open_transaction_does_not_ask` |
| 5 | `the_question_to_quit_replaces_this_one` |
| 6 | No new test: `cargo run --locked -p datadam-release -- check --tag v0.2.1` says "Ready to release 0.2.1" on the head |

Before the change six of the seven failed. The one for 4 passed, because that behaviour already existed.

## Choices

- **3, a transaction that began after the question.** Disconnect has no rule for that: agreeing disconnects at once. So Delete has none
  either, as the spec says. Only restarting for an update, and quitting while one is being installed, ask again.
- **5.** The question to quit replaces the one to delete, as it does for Disconnect. After Cancel there the connection is still there, and
  the question to delete does not come back.
- What Delete does has not changed; it moved to `delete_connection`, which both paths use.
- The README line about when Datadam asks now names deleting a connection.

## Checks, on the committed head

- Tests of all crates: 632 passed, 0 failed, and `quit_hook` ok. It was 625 on main; the seven new ones are the difference.
- `cargo clippy --workspace --all-targets`: exit 0. `cargo fmt --all --check`: clean.

## Not checked

- I did not start the real app or look at a picture of the question; the tests read its texts and click its buttons.
- No real server: the rollback is that of the fake one, whose session is closed without a commit.
- Linux.

## Seen, not changed

After a delete there are two messages: "Connection deleted", and then "Disconnected" with `#<id>` instead of the name, because the name is
gone by then. Main does this too (read in the code, not seen in the app).
