# Row graph: see which rows belong to a row

Points marked **(call)** were filled in by the writer, not said by the user.

## Intent

A row on its own says little: order 1044 is a customer number, a status and an
amount. The user wants to pick one row and *see* how it hangs together with
rows in other tables, with their data, in one picture. The peek window (`↗`)
shows one row at a time and only in one direction.

## Goals

- From a row in the data viewer, open a drawing of that row and the rows it is
  related to by foreign keys, in both directions.
- Look further from any row in the drawing, without losing where you came from.
- Stay usable on big tables: nothing is counted, and one slow table does not
  hold up the rest.

## Non-goals

- Editing in the drawing.
- Zooming, dragging blocks, saving or exporting a drawing.
- Guessing relations that are not declared as foreign keys; relations across
  connections.
- A diagram of the schema (tables without rows).
- **(call)** Opening it from a SQL result: a row there can come from several
  tables. The peek window keeps working there.
- **(call)** A refresh button. Close the tab and open it again.

## Anti-goals

- A drawing that fills itself with hundreds of blocks nobody asked for.
- A lookup that keeps the database busy without end: each has a time limit that
  the server itself enforces.

## Behaviour

### Opening

- Right-click a cell in the data viewer → "Show relations". Double-click still
  edits. It works in every connection mode: it only reads.
- It opens a tab of its own, titled with the table and the key: `orders 1044`.
  A composite key is joined with `, `. **(call)** Without a primary key the
  title is only the table name.
- **(call)** The same row opened again goes to the tab that is already there.
- **(call)** The starting row is shown at once as it is in the grid and fetched
  again by its primary key, so the drawing starts from current data. Without
  a primary key the grid's values are used. If the row is gone, the block says
  so.

### The drawing at the start

- The chosen row is the *starting block*, with an accent border. Rows it
  refers to are on its left, rows that refer to it on its right.
- Only direct relations are there (one step).
- A line per relation, with its arrow at the row that is referred to and the
  name of the foreign key column(s) next to it.
- **(call)** A key with a binary value (such as a `BINARY(16)` UUID) can not be
  looked up yet, as in the peek window. Such a relation is not left out
  silently: its block says "Binary keys are not supported yet".
- **(call)** One block per *foreign key*, not per table: with
  `billing_address_id` and `shipping_address_id` there are two blocks.
- No relations at all: "No foreign keys to or from this table".

### A row block (one row)

- Header: table name (with the database when it differs from the starting
  row's).
- Columns as *name → value*: primary key first, then foreign key columns, then
  the rest in table order, 8 at most. "Show all 40 columns" below when there
  are more; it toggles to "Show fewer".
- Values as in the peek window: *NULL* greyed, long ones cut with a tooltip as
  in the grid, binary as `[BLOB n bytes]`.
- Rows the starting row refers to are row blocks. A foreign key that is NULL
  gives no block. No such row: "No row in customer with id = 222".

### A list block (rows that refer to a row)

- Header: table name and the number of rows: `12 rows`, or `50+ rows`.
- Five rows, one line each: primary key and the first few other columns that
  fit, separated by ` · `. The foreign key column that brought us here is left
  out.
- "Show more" shows the next five, up to 50. After that: "Open table to see
  all".
- **(call)** Also a single row is shown as a list, so a block does not change
  shape with the data.
- **(call)** Relations without rows do not get a block each. They are named
  together in one grey block: "No rows in: refund, review".

### Growing and folding

- A click on a row block shows that row's direct relations; a second click
  folds them (and everything beyond them) in. Folding in keeps what was
  loaded, so opening again is instant.
- A click on a line in a list block makes that row a row block, connected to
  its line, with its relations. A second click on the line takes it away.
- **(call)** The drawing grows outwards: what is opened from a block on the
  left goes further left, from the right further right. The arrow, not the
  side, tells who refers to whom.
- **(call)** The block that was clicked stays where it is on the screen.
- **(call)** A row is in the drawing once, recognised by table and primary
  key. When a relation leads to a row that is already there, the line goes to
  that block. In a list its line is marked, and a click scrolls to the block.
  So the orders of customer 222 show 1044 marked. This also ends loops. Rows
  of a table without a primary key can not be recognised.
- One foreign key between two rows is one line. Customer 222, reached from
  order 1044, does get its list of orders, with 1044 marked, but no second
  line from that mark to order 1044. Order 1044, reached from that customer's
  list, gets no second customer block and no second line.
- **(call)** A block belongs to the block it was first opened from. Folding
  that one in takes it away, with every line to it, also when another list
  marks it; there it is an ordinary line again. Opening the fold again brings
  it back, unless the row was opened elsewhere in the meantime: then the line
  goes there.

### Moving around and getting out

- Scroll in both directions, with trackpad, mouse wheel or scroll bars. The
  tab opens with the starting block in the middle.
- "Open table" on every block opens its data tab, filtered on the row or, for
  a list, on the foreign key.
- **(call)** Right-click a value → "Copy value".
- **(call)** Tab and Shift+Tab go from pane to pane as everywhere. With the
  drawing focused, the arrow keys go through the blocks, their lines and their
  buttons, scrolling along, and Enter does what a click does.

### Loading and errors

- Every block loads on its own, with a spinner in the block.
- A failure is shown in that block with "Try again".
- **(call)** A lookup may take 10 seconds. Then the server stops it and the
  block says "Took longer than 10 seconds." For a list on PostgreSQL, which
  makes no index for a foreign key by itself, it adds: "Maybe `customer_id`
  has no index." "Try again" allows 60 seconds.
- **(call)** At most 4 lookups of a drawing run at once. Closing the tab
  or folding in drops the ones that wait; one that runs ends by itself or by
  its time limit.
- **(call)** A row with more than 20 relations shows the first 20 (rows it
  refers to first, then by table name) and "Show 20 more".
- **(call)** At 200 blocks the drawing stops growing and says so.
- When the connection is lost, what is there stays. A new lookup connects
  again, as elsewhere in the app; if that fails, the block says so. Deleting
  the connection closes the tab, as it does other tabs.

## Approaches

**Drawing** (picked: 1)

1. *Blocks from ordinary widgets*, placed by `pin` in a `stack`, over a
   `canvas` with only the lines, in a two-way `scrollable`. Themes, fonts,
   tooltips, clicks and tests work as elsewhere. No zoom.
2. *Everything on a canvas.* Smooth zoom, but text cutting, clicks, keyboard
   and tooltips have to be made by hand.

**Where it shows** (picked: own tab): room to grow, several rows open at once.
A panel next to the grid is too narrow; a window over the grid allows one.

**On a click** (picked: grow): making the clicked row the new middle keeps the
drawing small but never shows a longer chain.

## How

- Follow `docs/architecture/hexagonal-advice.md`: the graph (blocks, what is
  open, which lookups are needed, recognising a row) and the layout are plain
  Rust in `datadam-core`, without UI or driver types.
- **Layout (call):** two trees, left and right of the starting block. Blocks
  in a column have one fixed width; a parent is centred on its children and
  siblings never overlap. Heights follow from the number of lines, so
  positions are known without measuring.
- **Relations of a table (call):** a new port method gives, for one table, its
  primary key columns, the foreign keys it declares and those that refer to
  it, also from other databases (PostgreSQL: schemas). Cached per connection,
  cleared by Refresh like the foreign key cache. The peek window keeps its own
  way.
- **Rows that refer to a row (call):** a new port method: `SELECT * … WHERE
  fk = ? LIMIT 51`, prepared, long values cut as in the grid. Row 51 only says
  that there are more. The first 50 are kept, so "Show more" asks nothing.
  **No `ORDER BY`**: with a `LIMIT` it can make the server walk the whole
  primary key instead of using the index on the foreign key.
- The rows a row refers to come from `fetch_referenced`, with the same time
  limit.
- **Time limit (call):** by the server itself, so the query really stops, and
  without leaving a setting behind on a borrowed connection: a
  `MAX_EXECUTION_TIME` hint (MySQL), `SET STATEMENT max_statement_time`
  (MariaDB), `SET LOCAL statement_timeout` in a transaction (PostgreSQL).
- **Recognising a row (call):** by the primary key values in the row as it was
  *fetched*, never by the foreign key value that led to it or by the grid's
  text. Those can be written differently (`nl` and `NL`, `.000` in a time).
  A block that turns out to be a row that is already there gives way to it.
- An answer names its tab and block. One for a tab or block that is gone is
  dropped.

## Testing

- Core: graph and layout as plain unit tests: both directions, two keys to one
  table, a table that refers to itself, loops, composite and NULL keys, no
  primary key, binary keys, folding with a line from elsewhere, no overlap,
  the limits.
- App: with the fake database and `iced_test`: open, grow, fold, one failing
  block, late answers.
- Drivers: integration tests on MySQL, MariaDB and PostgreSQL for both new
  methods, a key from another database or schema, and the time limit.
- By hand in the real app: light and dark theme, scrolling, a long table.

## Left to the builder

Names, exact sizes, spacing and colours (within the existing style), the shape
of the lines, animation, how the 4 lookups are queued.
