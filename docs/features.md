# What Datadam can do

The full list, with the details. For a short one see the [README](../README.md); for what it cannot do
yet, see [Known limitations](limitations.md).

## Connections

- **Manage connections**: create, edit, test and delete them (MySQL, MariaDB or PostgreSQL,
  optional TLS). For MySQL and MariaDB, *Allow compression* makes exports and large results in SQL
  tabs faster over a VPN or a slow network. The rest is never compressed.
- **Passwords kept safe by the system keychain**: Windows Credential Manager, or the Secret Service
  on Linux (GNOME Keyring, KWallet, KeePassXC). On macOS they are encrypted in `passwords.json`, next
  to `connections.json`, and the key is in the Keychain. They are never in a file in
  readable form. Without a keychain (e.g. over SSH or on a bare window manager) Datadam asks for the
  password when connecting and keeps it for the session only. Untick "Save password" to be asked
  every time. For an account without a password, leave the question empty: Datadam remembers that once
  it is connected.
  The connections themselves are in `connections.json`: in
  `~/Library/Application Support/dev.datadam.datadam/` on macOS and `~/.config/datadam/` on Linux; on
  Windows in the default config directory.
- **Paste a database URL** to fill in a new connection: copy it and press *Paste URL* in the
  connection dialog, or `Ctrl+V` (`Cmd+V` on macOS). It takes `postgres://`, `mysql://` and
  `mariadb://`, also as `jdbc:`, with a library (`postgresql+psycopg2://`) or as a line of an `.env`
  file, and `host=… user=…` or `user:password@host/database` without a scheme. In a field `Ctrl+V`
  only does this for text with such a scheme, and in the password field never. Nothing is saved
  until you do. When it is not clear what the host is, or there is more than one, nothing is
  filled in and Datadam says why; in a password, write `@`, `/`, `#` and `?` as `%40`, `%2F`, `%23`
  and `%3F` to be sure. For another server or user the password from before is not used. TLS
  goes on unless the URL turns it off or says nothing about it, and a URL never turns on "Accept
  invalid certificates". An existing connection in *Normal* becomes *Cautious* when the server is not
  on your computer.
- **Connection modes**: *Read only* refuses writing SQL (before anything is sent) and row
  edits, and makes every session read-only on the server too (`SET SESSION TRANSACTION READ
  ONLY`, or `default_transaction_read_only` in PostgreSQL) so it refuses what slips through.
  *Cautious* asks for confirmation, naming the connection, before SQL or a row edit changes
  data. *Normal* does neither. A new connection to a server that is not on your own computer
  starts as *Cautious*, until you choose a mode yourself. That goes by the host you type, so an
  SSH tunnel to a production server looks local: choose the mode yourself there. On every connection, an `UPDATE` or
  `DELETE` without a `WHERE` asks for confirmation first, because it hits every row of its
  table. This is a guard against mistakes, not a security boundary: for real protection give
  the database user read-only grants.
- **Always the connection in view**: a bar above every tab names the connection, the database, the
  table and the server, with the mode when it is not *Normal*. Each tab has the connection's name
  too, and so has every window that changes data. An SQL tab on MySQL or MariaDB without a chosen
  database shows where its session really is, also after a typed `USE`.
- A MySQL or MariaDB server is recognized on connect (`VERSION()`), so you get a notice
  when a "MySQL" connection is actually a MariaDB server (or the other way round).

## Finding your way

- **Database Navigator**: connection → databases → tables/views, loaded lazily when expanded.
  The field above it keeps the tables and views with some text in their name. It only looks in
  what is loaded.
  An icon shows the type of each connection: a dolphin (MySQL), a seal (MariaDB) or an elephant
  (PostgreSQL).
  The dot on it is the status: green is connected, amber is connecting and red is failed. Without a
  connection the icon is dimmed. While you scroll, the rows of the database and the connection you
  are in stay at the top.
  The + makes a new connection, as File > New connection does.
  For PostgreSQL the middle level lists the schemas of the one database you connect to.
  Right-click for context menus, double-click a table to open its data.
- **Keyboard control** of the connection dialog and popup menus: Tab, Shift+Tab, Up and Down
  move between fields, Left and Right choose the type and mode, Space ticks a checkbox, Enter
  saves (or presses the focused button) and Esc closes. In a menu Right or Enter opens a
  submenu, such as File > New connection, and Left closes it. In the menu bar Left and Right go to
  the menu next to it. A question about open transactions starts on Cancel; Tab goes to the other
  button, and Enter or Space presses it.
- **Keyboard control of the main window**: Tab and Shift+Tab move between the navigator, the
  SQL editor and the result grid; the active pane has a coloured border (a click makes a pane
  active too). In the grid the arrow keys move the selected cell and Shift+arrow grows the
  block. In the navigator Up and Down move, Right expands, Left collapses or goes up,
  Enter opens a table, and Cmd/Ctrl+F goes to the filter: Down leaves it for the first match,
  and Esc clears it. In the SQL editor Tab indents; Esc leaves the editor.
- **Tabs** that do not fit scroll with the mouse wheel, or with the thin scrollbar above them. The
  active one comes into view when you go to it.

## Writing SQL

- **SQL editor** with syntax highlighting and a choice of default database (PostgreSQL: schema).
  - **Results show at once, and grow as you scroll**: the first rows are there while the rest comes
    in. Datadam asks for 1,000 rows, and for more when you scroll towards the end, so a query on a
    big table is quick; your own `LIMIT` is the only one to think of. For more rows it runs the query
    again, so without an `ORDER BY` they can change place. It only does this for a single query that
    reads and calls no other functions than the usual built-in ones. All else runs once, and in
    full on the server: a script shows the first 1,000 rows of each result, another statement up to
    100,000. That goes for a query with a function of your own too, or with one that does something,
    such as `NEXTVAL`: Datadam can't see what it changes.
    The second time is in a read-only transaction of its own, so a view that changes something is
    refused and your rows stay. Nothing runs again while your transaction is open (commit or roll
    back to load more), nor, without a chosen database, after the server closed the tab's session.
  - `Ctrl+Enter`: the selection, or else the statement under the cursor (like DBeaver)
  - `Ctrl+Shift+Enter`: the whole script; each statement gets its own result tab
  - **Suggestions while you type**: tables, columns, functions and keywords that fit the place in
    the query, from the real schema. After `JOIN` the tables with a foreign key to yours come
    first, and after `ON` the whole condition. It also knows aliases, subqueries and `WITH`.
    `Tab` or a click inserts, the arrow keys choose, and `Escape` closes the list. `Enter` inserts
    once you chose with the arrow keys, or opened the list yourself with `Ctrl+Space` or
    `Alt+Escape`, which works anywhere; otherwise it is a new line.
  - `Cmd/Ctrl+Z` undoes, word by word; `Cmd/Ctrl+Shift+Z` or `Cmd/Ctrl+Y` does it again
  - **Transactions per tab**: every SQL tab has its own database session. In *Manual commit*
    (the default, toggle in the toolbar) the first run that changes data opens a
    transaction; the toolbar then shows *Uncommitted: N* with Commit and Rollback. Reads
    never open one, and your own `BEGIN` / `COMMIT` work across runs too. DDL such as
    `ALTER TABLE` commits the open transaction implicitly in MySQL and MariaDB; the log says
    so. PostgreSQL can roll DDL back, so there it opens a transaction and waits for Commit
    like any other change. Closing the tab, disconnecting, deleting the connection,
    saving changes to it that need a new connection, or quitting with an open transaction
    asks first (and rolls back).
    Row edits in the data viewer are committed right away, outside the tab's transaction.
- **Saved queries**: a shortcut to a query on its connection.
  - `Cmd/Ctrl+S` in an SQL tab, or *SQL > Save query*, saves the whole text of the tab under a name,
    for the connection and the database of the tab. Press it again to save what you changed.
    `Cmd/Ctrl+Shift+S` saves it as another query. The tab has the name of its query, and a dot while
    the text or the database is not as it was saved.
  - `Cmd/Ctrl+O`, or *SQL > Saved queries…*, finds one again, from anywhere. Type a part of the name,
    the connection or the database; the one you opened last is on top. `Enter` opens it in an SQL tab
    on its own connection, and connects when that is needed. **Opening never runs it.**
  - `Cmd/Ctrl+Enter` in that window opens it on another connection that you choose. The query keeps its
    own: saving there changes the text only.
  - In the same window you rename and delete queries, also when their connection is not open.
  - Only SQL that reads can be saved, by the same check as *Read only*, and at most 1 MB of it.
  - Closing a tab or Datadam asks about changes that are not saved. When the query was changed or
    deleted in another window, saving asks what to do.
  - Deleting a connection asks whether to keep its queries. Those that you keep open on another
    connection, and saving one there makes that its connection.
  - They are in `queries.json`, next to `connections.json`. Only your account can read that file.
- **Errors that point at the mistake**: when the server refuses your SQL, Datadam shows what kind of
  mistake it is and marks it in the SQL, with a tip for common ones such as `==`, a comma too many, a
  misspelled keyword or a quote that is not closed. Copy gives all that the server said.

## Tables and results

- **Data viewer** per table with `WHERE`, `ORDER BY` and `LIMIT`. Type behind the keyword in the field;
  it has the colours of the SQL editor and the same keys for undo. `Enter` loads the rows, and `Tab`
  goes to the next field. Suggestions work as in the SQL editor, with the columns of the table:
  `Tab` inserts one, and `Enter` does once you chose it with the arrow keys.
  What you typed but did not run yet says so below its field and at the rows, which are still those
  from before.
- **Edit, add, duplicate and delete rows** in the data viewer: double-click a row (or
  right-click → Edit row…) to open it in a form, with a NULL checkbox per nullable column and
  the SQL shown before you save. The row is fetched again in full, so long values are never
  written back truncated. Each save is one parameterized statement matched on the primary
  key; tables without a primary key, views and binary columns are read-only.
  Boolean columns (`tinyint(1)`, or `boolean` in PostgreSQL) get a checkbox; `DATE`, `TIME`,
  `DATETIME` and `TIMESTAMP` columns get a 📅 button that opens a calendar and time picker,
  except PostgreSQL types with a time zone. You can always type the value by hand as well.
- **Sort by clicking a column header**: ascending, descending, then off. In the data viewer
  this sets `ORDER BY` and reloads, so it holds beyond the row limit; in SQL results it sorts
  the fetched rows (numbers by value, `NULL` first). The icon at the right of each header shows
  the order: two triangles when the column is not sorted.
- **Tables load without a flash**: when you sort, filter or refresh, the rows stay in view until
  the new ones are there. A refresh stays at the same row, and every tab keeps its place.
- **Structure** per table: columns, indexes, DDL (`SHOW CREATE TABLE`; for PostgreSQL
  rebuilt from the catalog) and **Info**: the estimated row count (with a button to count
  exactly), data and index size, next auto increment, engine, collation and dates, as far as
  the server keeps them. The data viewer shows the estimate next to the number of loaded rows.
- **Result grid** with virtual scrolling, NULL display, BLOB preview and copying
  (cell, row or everything as TSV). Numbers are at the right and other values at the left; the
  row numbers stay in view when you scroll to the right. A value that is cut off in its cell shows in
  full in a popup under the mouse.
- **Select cells like a spreadsheet**: click, drag or Shift+click a block; click a row number
  for the whole row; Cmd/Ctrl+A selects everything, Esc clears it. Cmd/Ctrl+C copies the
  selection as TSV (pastes into Excel or Numbers).
- **Export** the selection or all rows as CSV, TSV, Markdown, JSON, SQL `INSERT` statements or an
  HTML table, with a preview: copy it, or save it via the system save dialog, compressed as `.gz` if
  you like. A file whose name ends in `.gz` is always compressed. When not all rows of a
  query are loaded, the export runs it again and writes every row, up to your own `LIMIT`. A table tab
  does so too: you get all rows of the table, or all that match WHERE, however low *Limit* is. That is
  for the WHERE and ORDER BY of the rows in view, not for what you typed and did not load yet. *Copy
  all* in the menu of a result does the same. When the query can't run again, both take the loaded
  rows and say that there are more, or can be. A file you replace stays as it was until the export is
  complete. Closing the tab or the connection stops an export of all rows. *Copy all* of a table with
  more than about 100,000 rows asks first, as they all go through the memory. A selection, and a
  result that is loaded whole, are exported as loaded, with long values cut at 10,000 characters.

## Related rows

- **Follow foreign keys**: values of a foreign key column get a `↗`. Click it (or
  Cmd/Ctrl+click the cell, or use the cell menu) to see the row it refers to in a small
  window; follow keys in that row further, go back with `←`, or open the table filtered
  on that row. The back and forward buttons on the side of a mouse work here too, and
  outside the small window they go through the tabs and table filters you looked at
  before. Foreign keys are read per database (PostgreSQL: per schema) the first
  time they are needed; Refresh reloads them.
- **Show relations** in the menu of a row in the data viewer draws that row with the rows
  it refers to on its left and the rows that refer to it on its right, in a tab of its own.
  Click a row to see what is related to that one, and click again to fold it in; the arrow
  keys and Enter work too. The drawing only reads. Every lookup stops after 10 seconds, so
  a big table without an index does not hold up the rest.

## The app itself

- Light and dark theme, or follow the system (View menu). Datadam remembers what you choose in this
  menu.
- **Monospaced table font** (View menu): a result, with its column names, in the font of the SQL
  editor.
- **Updates itself** on macOS, when you ask it to or automatically (Help menu); see
  [Updating](updating.md).
- **Visible progress everywhere**: connection status dots, spinners and progress lines while
  connecting, loading or running a query (with elapsed time), toasts when work finishes or
  fails, flashes and shakes on new results of SQL and errors, and a pulsing dot on background tabs
  with new results. Turn the animations off under View → Animations.
