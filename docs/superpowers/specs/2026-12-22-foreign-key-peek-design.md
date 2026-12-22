# Foreign key peek: see the row a value refers to

## Intent

A foreign key value (e.g. `orders.customer_id = 1043`) is just a number in
the grid. The user wants to click it and see the referenced row in a small
window, without leaving the result, and follow further foreign keys from
there (order → customer → country).

## Goals

- Foreign key cells are recognisable and open a small floating window with
  the referenced row.
- In that window, foreign keys of the shown row can be followed; ← goes back.
- Works in the data viewer and in SQL results (columns that come straight
  from a table).
- Works on every connection mode (it only reads).

## Non-goals

- The reverse direction ("which orders refer to this customer?"). Later.
- Editing in the window (use "Open table").
- Foreign keys across connections; detecting relations that are not
  declared as foreign keys.

## Approaches (picked: A, A)

1. **Loading the foreign keys.** A: per database, on first need, one query
   (`information_schema.KEY_COLUMN_USAGE`), cached per connection; refreshing
   the connection in the navigator clears it. B: per table when shown; more
   round trips, and following a key in the window waits each time.
2. **Where the window shows.** A: floating at the mouse, like the context
   menus, kept inside the window. B: a side panel next to the grid.

## Behaviour (agreed)

- A cell whose column is (part of) a foreign key, with a non-NULL value, gets
  a small accent-coloured `↗` after the value.
- Open: click the `↗`, Cmd/Ctrl+click the cell, or right-click → "Show
  referenced row (customer)". Plain click still selects, double-click still
  opens the row editor.
- Window: title `shop.customer · id = 1043`, spinner while loading, then the
  row as a vertical list *column → value* (NULL greyed, long values cut with a
  tooltip, binary as `[BLOB n bytes]`). Foreign key values in it have `↗` too:
  clicking replaces the content and pushes the previous one on a back stack;
  `←` goes back. Buttons: "Open table" (data tab of the referenced table with
  a WHERE on this row), `✖`. Esc or a click outside closes it.
- No row found: "No row in customer with id = 1043".
- Composite keys: only when all columns of the key are in the result; the
  `↗` sits on each of them and opens the same row.

## How (decided)

- Foreign keys: `SELECT CONSTRAINT_NAME, TABLE_NAME, COLUMN_NAME,
  REFERENCED_TABLE_SCHEMA, REFERENCED_TABLE_NAME, REFERENCED_COLUMN_NAME,
  ORDINAL_POSITION FROM information_schema.KEY_COLUMN_USAGE WHERE
  TABLE_SCHEMA = ? AND REFERENCED_TABLE_NAME IS NOT NULL`, grouped per
  constraint (columns in ordinal order).
- Column origin: `ColumnMeta` gains `origin: Option<(database, table,
  column)>` from the protocol's schema / org_table / org_name; empty for
  expressions. The data viewer's own columns all have it.
- Fetching the row: `SELECT * FROM db.table WHERE c1 = ? AND … LIMIT 1`,
  prepared, untruncated values cut only for display.
- The window is one at a time; opening another replaces it.

## Left to the builder

Message and type names, cache invalidation details beyond "refresh clears
it", exact placement maths, styling.
