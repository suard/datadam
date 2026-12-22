# Export: select cells and export them in several formats

## Intent

Today results can only be copied to the clipboard as TSV (one row, or all).
The user wants to select a block of cells, like in a spreadsheet, and export
that block (or the whole result) in several formats, to the clipboard or to a
file.

## Goals

- Select a rectangular block of cells in the result grid (SQL and data tabs).
- Export the selection or all loaded rows as CSV, TSV, Markdown, JSON,
  SQL INSERT or HTML.
- Copy to the clipboard or save to a file.
- Cmd/Ctrl+C copies the selection as TSV (pastes into Excel/Numbers).

## Non-goals

- Exporting more rows than are loaded (a full table without the row limit,
  streamed to a file). Later, as its own feature.
- Selecting several separate blocks, or whole columns via the header.
- Re-fetching truncated cell values: export uses what the grid holds (cells
  are cut at 10,000 characters, binary cells are their preview).

## Approaches (picked: A, A, A)

1. **Selection.** A: on the existing virtualised grid, every cell reports
   press / enter / release; modifiers come from the existing keyboard
   subscription. No auto-scroll while dragging (use Shift+click for big
   blocks). B: a custom grid widget that maps the cursor to a cell; can
   auto-scroll, much more work.
2. **Export UI.** A: an Export dialog (what, format, header, preview,
   Copy / Save…). B: one menu entry per format and destination (12 entries,
   no preview).
3. **Saving.** A: the system save dialog via the `rfd` crate. B: our own
   path field.

## Selection (agreed)

- Click a cell: selects it. Drag, or Shift+click: rectangle from the anchor to
  that cell.
- Click a row number: the whole row; Shift+click a row number: a range of rows.
- Cmd/Ctrl+A (when no text field has focus): everything. Esc: clears it.
- Header click keeps sorting. Double-click still opens the row editor;
  right-click opens the menu, which acts on the selection (or the clicked
  cell when it is outside the selection: then the selection becomes that cell).
- Selected cells get a light accent background.
- Sorting, a new result, or switching result sets clears the selection.
- Stored per result (in `QueryState`) as anchor + focus (row, column) in the
  shown order, so export follows what the user sees (also when sorted).

## Formats (my call where not discussed)

Columns are the selected ones, in grid order; header = column names.

| Format | Details |
|---|---|
| CSV | Comma, `"` quoting when needed (RFC 4180), `\n` line ends, NULL = empty |
| TSV | Tabs, tabs/newlines in values escaped as now; NULL = empty |
| Markdown | Pipe table, `|` escaped, newlines as `<br>`, NULL = empty |
| JSON | Array of objects (`{"col": value}`), NULL = `null`, everything else a string (MySQL text protocol gives no reliable types) |
| SQL INSERT | One `INSERT INTO <table> (cols) VALUES (...);` per row, values quoted like the row editor's preview; NULL = `NULL`. Table: `db`.`table` for a data tab, an editable name for a SQL tab |
| HTML | `<table>` with `<thead>`, escaped text, NULL = empty |

Cmd/Ctrl+C copies the selection as TSV without header, like a spreadsheet
(my call); the dialog has the header option.

Cmd+C only acts when no text field or editor captured the key, so copying in
the SQL editor still works.

## Export dialog

Opened from the result toolbar ("Export…", replacing "Copy as TSV") and from
the cell context menu. Fields: Rows: Selection (n × m) / All (n rows) —
Selection disabled when there is none; Format (toggle buttons); Include
header (not for JSON / SQL); table name (SQL only); a monospace preview of the
first ~10 lines; buttons Copy, Save…, Cancel. Save… opens the system save
dialog with a suggested name (`<table or "result">.<ext>`), writes the file
off the UI thread, and shows a toast with the path or the error.

## Left to the builder

Module layout (suggested: `src/export.rs` with pure `fn export(rs, rows,
cols, format, options) -> String` plus unit tests per format), message names,
exact styling.
