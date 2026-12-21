# Row editor: edit, add and delete rows

## Intent

Users want to change data without writing SQL: edit values, add rows and
delete rows of a table, from the table data viewer, with the same feel as
DBeaver but simpler. It works on live databases, so a mistake must be hard to
make and easy to see before it happens.

## Goals

- Edit the values of one row in a form dialog, including setting NULL.
- Add a row (empty, or as a copy of an existing row) through the same dialog.
- Delete a row after a confirmation.
- Show the SQL that will run, live, before saving.

## Non-goals

- Editing in SQL-query results (no reliable source table per column).
- Editing tables without a primary key, and views.
- Editing BLOB/binary values.
- Batching several rows into one save, or inline cell editing.
- Detecting concurrent changes by others (last write wins).

## Anti-goals

- Silently writing truncated data back. The grid truncates long text
  (10 000 chars), so the dialog must never save a value it did not fully load.
- Building SQL by pasting values into strings. Values go as parameters.
- An UPDATE or DELETE that can hit more than one row.

## Approaches considered

- **A. Collect changes in the grid, save all at once in a transaction.** Most
  overview and undo, most work.
- **B. Save every cell edit immediately.** Simplest, but no overview or undo.
- **C. Row form dialog, saved per row.** Good for long text and many columns.

**Picked: C** (user's choice).

## Design

### Entry points (data viewer only)

- Double-click a row: **Edit row…**
- Row context menu (right click on a cell): **Edit row…**, **Duplicate row…**,
  **Delete row**.
- Toolbar button **+ Add row** next to Refresh.
- When the table has no primary key (or is a view, or a key column is binary)
  these are disabled, with the reason in a tooltip / note.

### Knowing the key

When a data tab opens, it also loads the table structure (columns with type,
nullability, default, extra; indexes). The primary key is the `PRIMARY` index.
The data tab keeps this as `editable: Result<Key, String>` (reason when not).

### The dialog

- Opening for edit/duplicate fetches the row again by primary key
  (`SELECT * … WHERE pk = ? LIMIT 2`), without truncation. If it is gone, or
  more than one row matches, the dialog shows the error and cannot save.
- One line per column: name, type, a key icon for key columns.
- Input: single-line text input; a multi-line editor for TEXT/JSON types or
  values containing a newline.
- Nullable columns have a **NULL** checkbox.
- Binary columns are shown read-only (`[BLOB n bytes]`) and never written.
- Edit mode: changed fields are marked.
- Insert mode: an empty field means "use the column default" (the column is
  left out of the INSERT); auto-increment columns start empty.
- Duplicate = insert prefilled with the row's values, except auto-increment
  columns, which start empty.
- Live SQL preview at the bottom (with `?` shown as the quoted values).
- **Save** / **Cancel**; Delete is a separate confirm dialog.

### Saving

- Edit: `UPDATE db.t SET changed cols = ? WHERE pk cols = ? LIMIT 1`. Nothing
  changed: Save is disabled.
- Insert: `INSERT INTO db.t (given cols) VALUES (?…)`.
- Delete: `DELETE FROM db.t WHERE pk cols = ? LIMIT 1`, after
  "Delete row id = 42 from shop.customer?".
- Values are sent as parameters (text or NULL); the server converts types.
- Success: dialog closes, the data tab reloads (filter/sort kept), toast,
  log line. Failure: the dialog stays open with the server error.
- A DELETE that affects 0 rows is an error ("row not found; it may have been
  deleted or its key changed"). MySQL reports 0 affected rows for an UPDATE
  that writes equal values too (`CLIENT_FOUND_ROWS` is off, and stays off so
  the SQL editor keeps reporting changed rows), so after an UPDATE with 0
  affected rows the driver checks on the same connection whether the key
  still exists; only if not is it an error.

### Layers

- `db::Connection` gets `fetch_row`, `update_row`, `insert_row`,
  `delete_row` (parameterized, MySQL driver implements them).
- `worker::Request`/`Response` get matching variants.
- `ui::row_editor` holds the dialog state and view; the app owns one optional
  row editor and one optional delete confirmation.

## Left to the builder

- Exact layout, colors and animation of the dialog (reuse the connection
  dialog's modal and styles).
- How column types map to single- vs multi-line input.
- Unit tests for SQL building; an integration test against MariaDB.
