CHANGES_REQUESTED

# Review: unit 1 of new-connection-menu (reviewer)

- Factory: 1a7fd1d-dirty. Base 77057a2, head 0dd3a2a445b83ed9fd462e0533f283ab7f39da34, in my own clone.
- **One should-fix that I want solved before landing (S1), and 1 nit.** S1 is a few lines in `navigator.rs`.
- The submenu itself is good: I could not break it with mouse, keyboard, animations or window edges.

## Checks on the pinned commit

| Check | macOS | Linux container (Ubuntu 24.04 arm64, normal user) |
|---|---|---|
| `cargo test --workspace --locked` | exit 0, 603 passed, plus `quit_hook` | exit 0, 565 passed |
| clippy `--workspace --all-targets --locked -- -D warnings` | exit 0 | exit 0 |
| `cargo fmt --all --check` | clean | not run |

## Should-fix

**S1. Connection names that fit on main now wrap and run into the next row, also in a window of the default size.**
`crates/datadam/src/ui/navigator.rs:100-108`

dev-1 reported wrapping as "seen, not changed" and assumed that it was no worse than on main. I rendered both, and it is worse. On main the
name came first and the type name got what was left. Now the icon comes first, and takes 30 px from the name.

| Window | Name | main | this commit |
|---|---|---|---|
| 1280 (default) | `orders@db-eu.example.org` | one line | wraps |
| 1280 (default) | `Shop production EU west 1`, mode Cautious | one line | wraps |
| 1000 | `Shop production EU` | one line | wraps |
| 1000 | `Shop production EU 1` | one line | wraps |

- **What happens:** a row is 24 px high, so the second line is drawn through the name below it. Both are hard to read.
  See `../look/review-names-1280-main.png` and `../look/review-names-1280-head.png`.
- **What should happen:** every name stays on its own row. A name that is too long is cut off.
- **Suggestion, tried:** `.wrapping(text::Wrapping::None)` on the name, and the mark for read only or cautious **before** the name.
  Result, in a window of 1000: `../look/review-names-1000-suggestion.png`.
- **Do not only turn off wrapping.** I tried that too: a long name then pushes the mark off the row. That mark warns people
  before they change data. Main already loses it with some long names, and the suggestion solves that as well.
- Please add a test: with a long name, the row is one line high and the mark is still visible.

## Nit (does not block)

- **N1** `crates/datadam/src/ui/focus.rs:509`: two entries can show the focus ring at once. Input: open File, press Down twice (ring on
  Quit), move the mouse over "New connection", press Enter. The ring appears on MySQL and stays on Quit, see
  `../look/review-two-rings.png`. Nothing goes wrong: Enter chooses MySQL, and Left goes back to Quit. Suggestion: hide the rings of the
  whole menu while its submenu is open, not only the one on the entry of the submenu.

## What was asked in particular

| Subject | Result |
|---|---|
| Keyboard with the submenu open | Right. Keys go to the submenu first. After Left the focus is on the entry again, and Right starts at the top |
| Submenu hidden or closed again | Right. No focus is left behind, because a closed submenu keeps an empty layer |
| Animations on | Right, for fast keys while both menus still move, and when only the submenu moves. Mouse too |
| Left and Right in the other menus | They do nothing now in the connection, View, Help and + menus, and do not reach the navigator below. Up, Down and Tab still work. **I agree with this change**, and the README describes it |
| Contents that change while a menu is open | No crash and no wrong choice when the connection of an open menu disappeared. A late "open submenu" for a menu without that entry shows nothing |
| Mouse layers | A click on the separator, on the edge of a menu, or on a navigator row below closes the menu and does not reach the row |
| Quit question above menus | Right. With a menu still open under a question, keys, hover and clicks do not reach the menu. The first Escape cancels the question, the second closes the menu |
| Window edges | 867 positions in three window sizes (800x500, 1000x600, 1280x800), at every edge and in between: always inside the window, never over its own menu |

dev-1's choices 1 (welcome buttons without "+") and 2 (icon before the name) are fine, with S1 solved for the second. All names in the
navigator now start at the same place.

## Spec and standards

All other requirements are met. The submenu is a general menu item, the icons are drawn with iced and there is no new dependency. I looked at
seven of the fourteen pictures: they are readable in light and dark, and the letters tell the types apart without the colours. The decision
which submenu is open is in `App::update`. README and ARCHITECTURE are correct.

## Not checked

- The real app. Everything above comes from the headless renderer with real events, which keeps hover and focus as a window does.
- Touch, and a screen reader.

I added four pictures to `look/`, all starting with `review-`. The names in them are made up.

**Merge danger:** low. It is only the interface, and one commit undoes it.
