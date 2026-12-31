# Tooltips

Status: approved 2026-12-31.

## Why

Tooltips show at once, can cover what they are about, and all look like one block of small text. iced's
own tooltip has a delay per widget only, never switches sides, and stays open after a click.

## Design

One widget of our own, `ui/tip.rs`, replaces iced's tooltip in all 18 places.

**Timing**
- Opens after 500 ms on the widget.
- Buttons, tabs and marks: at once when another tooltip closed less than 300 ms ago.
- Values (grid cells, related rows): always 500 ms, counted from when the mouse last moved.
- Closes when the mouse leaves, and on a click, scroll, key press or loss of window focus. After those
  it stays closed until the mouse has left the widget. It never captures the event: Escape still does
  what it did.
- Never open while a menu or the foreign key peek is open, while a mouse button is down, nor behind a dialog. Tooltips inside a dialog do work.

**Placement**
- 6 px from the widget, and at least 8 px from the edge of the window.
- On the preferred side. Without room there, on the opposite side if that has room, otherwise on the
  side with the most. Then moved along that side to fit.
- Above or below a widget it starts at the same left edge. Next to a widget wider than itself it is at
  the mouse instead. A value is below or above its row, never over it. It stays where it opened.
- Only the visible part of a widget counts, when the rest is scrolled out of view.
- The mouse goes through it, as now.

**Look**
- Its own style, not that of menus: slightly raised background, thin border, softer shadow, in both
  themes. Fades in briefly, unless animations are off.
- Optional parts: a title, a muted detail next to it (a type, a shortcut), and text below.
- At most 360 px wide for hints and 480 px for values; at most 10 lines, then `…`.

## Approaches

- **Our own widget (chosen):** solves all of this in one place; `caret_popup.rs` already works in a
  similar way. More code to maintain.
- Tuning iced's tooltip: little work, but no switching sides, shared delay or closing on a click.
- One layer at the root of the app: the most control, but state and messages for every hover.

## Tests

- The delay is a setting of the app's tooltip state, next to the shared "last closed" time. It is 500 ms
  in the app; `Window::new` in `tests/window` sets it to 0, so existing tests see a tooltip at once.
- With 0 ms there is no waiting at all: the first mouse event over a widget opens it.
- One test file, `tip_app.rs`, puts the real delay back. It covers: not open before 500 ms, open after,
  at once on a neighbour, not at once in the grid, restarting while the mouse moves, and each way to close.
- The widget takes the time from the frame, not the clock, so those tests step through time and never sleep.
- Placement is a plain function, with unit tests for every side, edge and corner, and for a tooltip that
  fits nowhere.
- One test checks that the app itself starts with 500 ms, since the other tests would not notice.

## Not changing

What the tooltips say, except for splitting it into the parts above. No tooltips on keyboard focus, and
no selecting or copying text from one. No user setting for the delay.

## Left to the builder

Exact colours, shadow and fade time, checked in screenshots in both themes at 800×500 and 1280×800.
