# Look-check of U4, second round (dev-1, blueprint 1a7fd1d-dirty)

Rendered from `5fa1128` with the iced_test simulator, using fakes only: not the real app, config or a server.
1280x800 at 2x (PNG 2560x1600). I looked at all ten states. After the last fix, which only touches menus, I
rendered everything again and looked again at the three menu images. Contrast was measured from the pixels.
Not shown: hover, focus and animation, the failed strip in dark, and windows narrower than 1280.

| File | Shows |
|---|---|
| `01-available-light.png`, `02-available-dark.png` | Available |
| `03-preparing-light.png` | Preparing, 4.4 of 8.7 MB |
| `04-staged-light.png` | Staged |
| `05-installed-light.png` | Installed |
| `06-failed-light.png` | Failed (download not verified) |
| `07-whats-new-light.png` | What's new unfolded |
| `08-help-menu-light.png`, `09-help-menu-dark.png` | Help menu |
| `10-help-menu-blocked-light.png` | Help menu of a copy that cannot update |

## Fixed (D32)

| Was | Now |
|---|---|
| The strip blended into the menu bar | A light tint of the accent color, with a line under the menu bar |
| Failed looked like every other state | The same in orange, the app's existing caution color |
| Outlined buttons were faint: border contrast 1.17 light, 1.23 dark | 3.91 light, 3.85 dark, 4.03 on orange |
| The end of the progress bar was nearly invisible: 1.17 | An outlined bar, 3.91 |
| Menu labels did not line up | Check marks have a column of their own, in the View menu too |
| The keychain line: 4.40 | 7.85 |

A unit test now guards the contrast of the strip in both themes, failed or not.

All popup menus became 20 px wider (260). The new column first made "Updates: only in Datadam.app" wrap through the
line below it. I saw that in image 10; there is a test for it now.

## Still there, left as decided

- 10: the reason has the same grey as the disabled entries above it.
- 03: the strip is about 13 px taller than in the other states (it was 9), so the panes shift when a download
  starts and ends. The clearer progress bar costs the difference.
- 07: "What's new" looks the same open and closed; the notes are plain text, with "-" for bullets.
- 01 to 07: the strip text, the "File" label and the panel title start at different distances from the edge.
- 06: capital after the colon: "Updating failed: The download...".
- White on the blue button (4.42) and the version in the dark menu (4.48) are just under 4.5: existing colors.

## Not a fault of the app

- "Loading structure..." and "0 ms" or "1 ms" in the log come from the demo setup.
- The half row at the bottom of the grid is ordinary scrolling.
- 0.2.0, its notes and all rows are made up.
