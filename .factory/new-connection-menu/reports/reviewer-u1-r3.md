APPROVE

# Review: unit 1 of new-connection-menu, round 3 (reviewer)

- Factory: 1a7fd1d-dirty. Delta 7bfa3a9..86c162c1bb745f3828c9ff053320f7dbc55b9be2 (one commit), in my own clone.
- No findings. S1, N1 and S2 are all fixed. I would merge this.

## The change

Only `crates/datadam/tests/new_connection_app.rs`: `all.width > 8.0` is now `all.width > 4.0`, with a comment that says why. The check that the
mark is not cut off is unchanged. No app code changed, so what I rendered in round 2 still holds.

## Checks on the pinned commit

| Check | macOS | Linux container without an emoji font (Ubuntu 24.04 arm64, normal user) |
|---|---|---|
| `cargo test --workspace --locked` | exit 0, 605 passed, plus `quit_hook` | exit 0, 567 passed, 0 failed |
| clippy `--workspace --all-targets --locked -- -D warnings` | exit 0 | not run again; it was clean in round 2 |
| `cargo fmt --all --check` | clean | not run |

`a_long_name_stays_on_its_row_and_keeps_the_mark_visible`, which failed there in round 2, now passes on Linux.

## Not checked

- The real app, and GitHub's own Arm runner. The first push shows the second.

**Merge danger:** low. It is only the interface and its tests.
