# New connection: a submenu with an icon per database type

Author: orchestrator. Status: approved by the human on 2026-12-28. Size: small, one unit.

## Why

The human wants adding a connection to look better and be clearer. Today the File menu has three loose lines, "New … connection…", the
+ has a bare list of names, and nothing shows at a glance what type a connection is.

## What

1. **File menu:** one line "New connection ▸" replaces the three. Its submenu lists the types in `DriverKind::ALL`, each with its icon.
   Choosing one opens the form for that type, as now.
2. **The + in the navigator** opens that list directly, with the icons.
3. **The same icon** in the navigator (it replaces the grey type name, which moves to a tooltip), on the welcome buttons, and on the type
   buttons in the form.

### How the submenu behaves

- Opens on hover, click, Enter or Right. Left closes only the submenu; Escape or a click next to it closes everything.
- Once open, passing over "Quit" does not close it, so moving the mouse diagonally to a type works.
- It stays inside the window: at the right edge it opens to the left.
- Built as a general menu item, so another menu can have a submenu later.

### The icons

- **Our own, not the official logos.** The human chose official logos, with our own where those are not allowed. The owners' pages allow
  none of the three without permission (checked 2026-12-28): MySQL needs a written agreement outside websites, PostgreSQL asks for
  permission for uses its policy does not name, MariaDB asks for clearance. None gives a licence for the files, and this repo becomes public under MIT.
- A small rounded tile with letters, "My", "Ma" and "Pg", each in its own colour. No dolphin, sea lion or elephant, nor anything that looks like one.
- Readable in the light and dark theme, at the text size of the navigator. The letters tell them apart too, not only the colour.
- Drawn with iced itself: no image files and no new dependency.

## Not in this task

A separate window, SQLite, changes to the fields of the form, the official logos (possible later, with permission).

## Approaches

- **Separate window:** all of the app would have to handle several windows, quitting included. Dropped.
- **Submenu with icons:** chosen by the human. Little work, and it fits the menus Datadam already has.

## Done when

- Tests cover the submenu with mouse and keyboard, the window edge, and that each entry opens the form for its type.
- The human has seen pictures in light and dark before it lands on `main`.
- Reviewed; suite, clippy and fmt are green; the README is correct where it describes the menus.
