# Tab strip

Status: approved 2026-12-30.

## Why

When the tabs do not fit, a 10 px scrollbar covers their lower edge. The tabs should look as calm as
in PhpStorm.

## Design

- A scrollbar of 2 px at the top of the pane, above the tabs, only when they do not fit. It can be
  dragged; the whole strip above the tabs (7 px) takes the mouse. The strip is always there, so
  nothing shifts.
- The scrollbar fades in while the mouse is over the tab bar or the tabs scroll, and fades out after
  that: at once when the mouse leaves, and a second after scrolling without the mouse there. With
  animations off it comes and goes without a fade.
- A fade of 24 px at an end behind which there are more tabs.
- Tabs that are not active have no border. The active one looks as before.
- The mouse wheel scrolls the tabs, without Shift.
- The active tab scrolls into view when it becomes active or wider, when the strip gets another
  width, or when the user opens it again. It stays in view when tabs before it close. Not otherwise,
  so the user can scroll away from it.
- 4 px between the tabs, and no extra space below them.
- The ✕ of a tab that is not active is muted until the mouse is over the tab.
  Under the mouse its button is darker than the tab, on every tab.

Later: a list of all tabs behind a button at the right.

## Approaches

- **A widget around iced's scrollable (chosen):** hides its scrollbar and draws ours.
- iced's scrollbar, thinner: it can only be at the bottom, and there are no fades.
- A scrollable of our own: repeats what iced has for touch, focus and overlays.
