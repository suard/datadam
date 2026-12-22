# Keyboard navigation between panes, in the grid and in the navigator

## Intent

On macOS (and elsewhere) the arrow keys do nothing in the Database Navigator or
in a result grid, and there is no way to move between panes without the mouse.
The user wants to work with the keyboard: Tab to move between panes, the arrow
keys to move through a table (grid). PR #1 (Tim) only added keyboard control to
the connection dialog and popup menus; this extends it to the main window.

## Goals

- **Tab / Shift+Tab** move to the next / previous pane. The active pane shows a
  clear border (primary colour), so it is obvious where keys go.
- **Clicking** in a pane makes it the active pane.
- **Grid** (result grid of a SQL tab or data tab): the arrow keys move the
  selected cell; **Shift+arrow** grows/shrinks the selected block (anchor stays,
  focus moves), like a spreadsheet. The grid scrolls so the focus cell is
  visible (vertically and horizontally). Everything that works on the selection
  (Cmd+C, export of the selection, right-click menu, row editor) works on a
  keyboard selection too, because it is the same `GridSelection`.
- **Navigator**: ↑/↓ select the previous/next visible item; → expands a
  collapsed connection/database, or on an expanded one moves to its first child;
  ← collapses an expanded item, or moves to its parent; **Enter** on a table
  opens its data (as a double-click does), on a connection/database it toggles
  it (as a click on it does). The selected item scrolls into view.
- **SQL editor**: Tab inserts indentation (4 spaces) instead of moving pane.
  **Esc** leaves the editor (iced already unfocuses a text editor on Escape);
  after that Tab moves pane again. When Tab arrives at the editor pane, the
  editor gets the text focus.

## Tab order

Navigator → SQL editor (only in a SQL tab) → grid (only when the active tab
shows a result grid with rows) → back to Navigator. Shift+Tab goes the other
way. Panes that do not exist for the active tab are skipped. The Log pane is
not in the order (nothing to navigate). A structure tab has no grid or editor:
the order is then just the Navigator.

## Non-goals

- Page Up/Down, Home/End, Cmd+arrow jumps in the grid (possible later).
- Enter in the grid (e.g. open the row editor) — later.
- Keyboard control of the row editor, export dialog, password prompt, confirm
  dialogs (separate work; Tim's `ui::focus` widgets fit those).
- Keyboard control of the data tab's filter/ORDER BY fields beyond what text
  fields already do, and of the structure tab.
- Switching between editor tabs with the keyboard.

## Anti-goals

- Keys must never reach the main window while a dialog, popup menu or FK peek
  is open (`focus::trap` already captures them; keep it that way).
- Typing in any text field or the SQL editor must never be hijacked: arrows and
  Tab that a widget uses stay with that widget.

## Constraints

- iced 0.14. There is no pane focus in iced; only text fields/editors have
  keyboard focus.
- Keys reach the app through the existing `shortcut` subscription
  (`event::listen_with` in `src/app.rs`). The app acts on Tab/arrows/Enter only
  when the event status is `Ignored` (no widget used it). A focused text field
  or the editor captures arrows; the SQL editor must also capture Tab (via
  `text_editor::key_binding`, inserting the indentation).
- The grid is virtual (only visible rows are built); scrolling into view uses
  `operation::scroll_to(grid_body_id(tab), ..)`, row height `ROW_HEIGHT` (24)
  and the column widths from `column_widths`. The header is kept aligned by the
  existing `GridScrolled` handling.

## Approaches

- **A. Track the active pane in the app** (chosen). `App` holds which pane is
  active (navigator, editor, grid). Clicks set it, Tab/Shift+Tab change it.
  Keys come through `shortcut` when no widget used them; arrows update the
  existing `GridSelection` or `app.selected`. Reuses the selection that copy,
  export and the row editor already use; testable through `App::update`.
- B. Wrap panes and cells in Tim's `focus` widgets (stops/scope). One system
  with the dialogs, but a stop per cell does not fit a virtual grid with
  thousands of cells, nor Shift-extend or scrolling into view. Rejected.

The user picked A.

## Decided with the user

- Tab/Shift+Tab switch panes; arrows navigate the grid.
- Tab inside the SQL editor indents; Esc leaves the editor (my recommendation,
  user agreed).
- Track the active pane in the app (approach A).

## My calls (user may correct)

- Navigator keys (↑/↓/←/→/Enter) as above — the user only named the grid.
- Log pane is not in the Tab order.
- First arrow in a grid without a selection selects the top-left cell (row 0,
  column 0); arrows stop at the edges (no wrap).
- Indentation in the editor is 4 spaces.
- The active pane's border: 1.5 px in the theme's primary colour on the pane
  container; inactive panes keep today's style.
- Clicking a grid cell/row number → grid; clicking/typing in the editor →
  editor; clicking a navigator row → navigator. Opening a tab from the
  navigator (double-click/Enter) keeps the navigator active.
- Clicking **anywhere** in a pane makes it active: empty navigator space, the
  grid header, the result buttons and toolbars included (not only rows/cells).
- Tab or Shift+Tab that moves the pane also takes the text focus away from a
  text field that had it (data tab filter/ORDER BY/limit, max-rows), so a
  field never keeps swallowing arrows while the border says "grid". Clicking
  such a field makes its pane active (the grid pane for the data tab fields
  above the grid; the editor pane for the SQL toolbar).
- Cmd+A / Cmd+C keep working as today (grid, when no widget used the key).
  Esc only clears the grid selection when the grid is the active pane, so Esc
  to leave the SQL editor does not wipe the selection.
- When the active pane disappears (tab closed or switched to one without that
  pane), the active pane falls back to the Navigator.

## Left to the builder

- Where exactly "active pane" lives and how clicks are detected (per message
  or a mouse area around the pane).
- How the navigator's visible order is computed (it must match what the view
  shows: connections, their databases when expanded, their tables when
  expanded) and how it scrolls the selected row into view.
- Test layout: unit tests on the key handling through `App::update`, plus a
  view-level test that Tab in the SQL editor inserts indentation and is
  captured.
