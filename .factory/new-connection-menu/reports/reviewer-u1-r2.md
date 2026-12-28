CHANGES_REQUESTED

# Review: unit 1 of new-connection-menu, round 2 (reviewer)

- Factory: 1a7fd1d-dirty. Delta 0dd3a2a..7bfa3a94caee941b9ba2b5c797119187577ed3bc (b3da236, 7bfa3a9), in my own clone.
- **The app is right: S1 and N1 are both fixed, and nothing else visible changed.**
- **One should-fix, in a test only (S2):** the new test for S1 fails on Linux without an emoji font. It is a change of one number.

## Checks on the pinned commit

| Check | macOS | Linux container (Ubuntu 24.04 arm64, normal user) |
|---|---|---|
| `cargo test --workspace --locked` | exit 0, 605 passed, plus `quit_hook` | **exit 101**: 566 passed, 1 failed (with `--no-fail-fast`) |
| clippy `--workspace --all-targets --locked -- -D warnings` | exit 0 | exit 0 |
| `cargo fmt --all --check` | clean | not run |

## Should-fix

**S2. `a_long_name_stays_on_its_row_and_keeps_the_mark_visible` fails on Linux without an emoji font.**
`crates/datadam/tests/new_connection_app.rs:383`

- **Input:** `cargo test --workspace --locked` in a plain Ubuntu 24.04, which has only the DejaVu fonts.
- **What happens:** without an emoji font, 🔒 is drawn as a fallback box of 7.875 px wide. The test asks for more than 8 and fails.
  The mark itself is completely visible: its whole width and its visible width are the same.
- **What should happen:** the test passes, because the mark is not cut off.
- **Suggestion, tried:** `all.width > 4.0`. All 15 tests in this file then pass in the same container. The check that the mark is not cut
  off stays as it is.
- **What it means for CI:** I do not know if CI would turn red. GitHub lists `fonts-noto-color-emoji` for its x64 image. For
  `ubuntu-24.04-arm`, which `ci.yml` uses, I found no list of packages that confirms it. The test should not depend on it.

## The fixes, rendered

| Finding | Result |
|---|---|
| S1 | Fixed. Six names, in windows of 1280, 1000 and 800 wide: every name stays on its own row and is cut off at the end. The mark is always visible, as D3 asks. See `../look/review-r2-names-800.png`, and `../look/08-long-names-*`, which I also looked at |
| N1 | Fixed. With the same steps as in round 1, only MySQL has the ring. After Left it is back on Quit. See `../look/review-r2-one-ring.png` |

I agree with dev-1's choice not to add a tooltip with the full name.

## Nothing else visible changed

I rendered 122 views on 0dd3a2a and on this commit, in light and dark, and compared every pixel.

- **104 views that should be the same are identical:** the welcome screen, the form for each type, the navigator with short names, an opened
  connection with databases and tables, all menus with and without the keyboard, and the submenu by mouse and by keyboard.
- **18 views differ, only where they should:** the names and marks in the navigator, and the ring around Quit while the submenu is open.

## Not checked

- The real app.
- The test on GitHub's own Arm runner.

**Merge danger:** low. After S2 a look at that one line is enough for me, with one run of this test file on Linux.
