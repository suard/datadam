# Saved queries: design

Issue 39. Agreed with the maintainer on 1 January 2027. What is marked *(our call)* was not discussed.

## Why

The goal is a **shortcut**: choose a query by name, and Datadam opens the right connection with that query ready.
You only press run. Now a query lives in its tab. Close the tab or the app, and it is gone.

**Goals**
- From anywhere in the app to a query that is ready to run, in a few keys.
- Always on the connection that it belongs to, without having to guess which one that is.
- A change that took work, such as an extra join, is never lost without a word.

**Not now:** saved queries in the navigator, one query for all connections, folders, fields to fill in, import and export as
`.sql` files, and the history (#38).

**What would make this a failure**
- A saved query runs by itself.
- A query opens on another connection than the one you think.
- A saved query is lost, by a crash, a full disk, a second window or a deleted connection.

## Approaches

**Where you find them.** Chosen: a search window with a shortcut. It is the fastest, and still works with a hundred queries.
Not chosen: under each connection in the navigator, where you first have to find the connection (may come later), and straight in
the *SQL* menu, which has no search and gets too long.

**Where they are kept.** Chosen: a file of Datadam's own that only its owner can read, as the connections are kept. It is simple
and goes along in a backup. A value in the SQL, such as an email address, can be read in it. Not chosen: an encrypted
file, where losing the key in the keychain loses all queries, and loose `.sql` files, which are hard to tie to a connection.

**Two connections to the same database.** Chosen: a query has one connection, and you can open it on another by asking for that.
There is one text, so no copies that drift apart.

## Saving

- `Cmd/Ctrl+S` in an SQL tab, or *SQL > Save query*. The first time it asks for a name. The window also shows the connection and
  the database, which come from the tab and cannot be changed there.
- It saves the whole text of the tab. Never results or passwords of a connection.
- After that, `Cmd/Ctrl+S` updates the same query. A new database chosen in the tab is saved too *(our call)*.
- `Cmd/Ctrl+Shift+S`, or *Save query as…*, makes a second query under another name. The tab then belongs to that one.
- **A name** is 1 to 100 characters without spaces around it, and is unique for its connection, where capitals make no
  difference *(our call)*. If it is taken, Datadam asks whether to replace the other query.
- **The database** is the one chosen in the tab. If none is chosen and a typed `USE` went to another one than the connection's
  default, it is that one. Otherwise the query has none, and opens without one. The window shows what will be saved *(our call)*.
- **Only SQL that reads.** Each statement goes through `is_write`, the check of *Read only*, for the dialect of the
  query's connection, and also for that of the tab if it differs. So `SHOW` and `EXPLAIN` may be saved, and `UPDATE`, `SET` or `SELECT … INTO OUTFILE` may not. Datadam says which
  statement it is, and saves nothing. This is a guard against mistakes and has the same limits as *Read only*: it does not see through a
  function of your own.
- A tab without a statement, or with more than 1 MB of text, cannot be saved. Datadam says why *(our call)*.
- It is saved only once it is on disk. If that fails, Datadam says so and the tab still counts as changed.

```
┌─ Save query ───────────────────────────┐
│ Name   Orders without payment          │
│ For    Shop production · shop          │
│                       Cancel   [Save]  │
└────────────────────────────────────────┘
```

## Finding and opening

`Cmd/Ctrl+O`, or *SQL > Saved queries…*. It works in every pane, but not while another window or question is open.

```
┌─ Saved queries ────────────────────────────────────┐
│ 🔍 pay                                             │
├────────────────────────────────────────────────────┤
│ ▸ Orders without payment     Shop production  shop │
│   Payments per month         Shop test        shop │
├────────────────────────────────────────────────────┤
│ SELECT o.id, o.created_at FROM orders o LEFT JOIN… │
└────────────────────────────────────────────────────┘
  Enter: open    Cmd+Enter: open on another connection
```

- It lists the queries of all connections, also of those that are not open. *Read only* and *Cautious* show as they do in the tabs.
- The one opened last is on top, so a query you often need is `Cmd+O`, `Enter`. One that was never opened counts from when it was
  saved *(our call)*.
- Each word that you type has to be in the name, the connection or the database. Capitals make no difference. It does not search in the SQL *(our
  call)*.
- Up and Down choose, `Enter` or a double click opens, `Esc` closes. Below the list are the first lines of the SQL.
- **Opening never runs anything.** The query comes in a new SQL tab with its connection and database. If the tab in view is an SQL tab of the
  same connection, without text, results or a transaction, it takes that one.
- If the query is open already in a tab **on the connection that you ask for**, Datadam goes to that tab. A tab with it on another connection does
  not count, so `Enter` never lands on the wrong connection *(our call)*.
- If the connection is closed, Datadam opens it, and asks for the password if that is not saved. The text is there
  already. If connecting fails, the tab and its text stay.
- If the database is not there any more, the tab has no chosen database, and a message names the one that is missing *(our call)*.
- **Open on another connection** (`Cmd/Ctrl+Enter`, and a button) asks which one. The query keeps its own connection: saving in
  that tab updates the text, but not the connection or the database. With another kind of server, such as MySQL and PostgreSQL, a message says
  that the SQL may not work there. The bar above the tab names the connection that it really uses, as now.
- **Rename** and **Delete** are in the same window, for the chosen query. Delete asks first. They also work when the connection is not open.
  A tab that has the query open then gets the new name, or becomes an ordinary SQL tab with its text.

## The tab

- It has the name of the query, instead of "SQL".
- A dot shows that the text or the database is not as it was saved. Undoing back to the saved text removes it *(our call)*.
- Closing such a tab asks:

```
Save the changes to "Orders without payment"?
  [Save]   [Save as new…]   [Don't save]   Cancel
```

- If the text now has a statement that writes, the question says so, and the two ways to save are off.
- The tab closes only after the save worked.
- Closing the app, or restarting for an update, asks once for all such tabs, with their names: *Save all*, *Don't save* or *Cancel*. If one cannot be
  saved, Datadam stays open and shows that tab *(our call)*.
- Disconnecting leaves the tabs and their text as they are, as now, so it does not ask.
- The question about an open transaction stays as it is, and comes after this one *(our call)*.
- An ordinary SQL tab closes without a question, as now.

## When something else changes

- **Deleting a connection** that has saved queries asks first, and says how many. You choose to keep them or delete them too. Keep is the
  default *(our call)*. Then come the questions about changes that are not saved (not for queries that go too) and about an open transaction. Nothing is
  deleted before all are answered, and *Cancel* stops everything. Without saved queries or changes it stays as now. Kept queries stay in the list, with the name the connection had and "deleted" behind it. Opening one
  asks for another connection. Saving it there makes that its connection *(our call)*.
- **A connection that this window does not know**, but that was not deleted here, such as one made in a second window: the query says "connection not found". It
  can be opened elsewhere, but keeps its own connection. That two windows can overwrite each other's `connections.json` is an older limit, and not part of this.
- **Changing a connection**, also to another server: its queries stay with it.
- **Two windows of Datadam**, or two tabs: each save reads the file again under a lock and changes only its own query, so neither loses one. If
  the query was changed elsewhere since this tab opened it, Datadam asks: *Replace*, *Save as new* or *Cancel*. If it was
  deleted elsewhere: *Save as new* or *Cancel*. The list is read
  again each time it opens.
- **A file that cannot be read** is renamed and kept, as with the connections, and Datadam says where it is. Only a save does that.
- **An older Datadam** does not know the file and leaves it alone.

## For the builder

- The file is `queries.json` in the config folder, next to `connections.json`, written with `private_file::write`. It has a version
  number. Each query has an id, name, connection id, the last known name and kind of the connection, database, whether that connection was deleted, SQL, a number that
  goes up with each change, and when it was last opened.
- Core has the rules (names, search, order, what may be saved) and a port. `datadam-infra` has the adapter with the lock. Reading, writing and the
  check go through the worker. In the app it is a topic of its own, as ARCHITECTURE.md describes.
- With 1,000 queries every update and frame stays under 4 ms, shown in `budget.rs`. So does comparing a large text with what was saved.
- `docs/features.md` and a file in `changes/` say how it works.

## Done when

- Save a query, restart Datadam, press `Cmd+O` and `Enter`: it is there, on the same connection and database, and nothing ran.
- SQL that writes is refused, in both dialects, with the statement named.
- Tests show that no query is lost by a full disk, a crash while saving, two windows, a damaged file or a deleted connection.
- Closing a tab or the app, or deleting a connection, never loses a change to a saved query without asking.
