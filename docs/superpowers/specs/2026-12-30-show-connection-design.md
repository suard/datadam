# Always show which connection you are on

Status: approved by the human on 2026-12-30. **(call)** marks what the writer filled in.

## Why

The human is afraid of changing something in the wrong database. An open table says nowhere by name
which connection it is on: two tabs `public.klant`, one of test and one of production, look the same.
The navigator can even mark another connection than that of the open tab. *Cautious* and *Read only*
only show a small mark, and a new connection is *Normal*, which shows nothing.

## Goals

- In every tab, and in every window that changes data, you can read which connection and server it is,
  without having set anything.
- A new connection to a server elsewhere starts *Cautious*, unless the human chooses otherwise.

## Non-goals

- Colours or labels per connection (production, test), chosen by the human.
- Extra confirmations. *Normal* asks nothing more than now.
- Changing existing connections. The navigator following the tab.

## Anti-goals

- Meaning that only a colour carries. A bar that hides the name when room is short.

## Approaches

| Way | For | Against |
|---|---|---|
| **A. Always show the connection, and suggest *Cautious*** (picked by the human) | Works without settings, uses the mode that is there | One line of height |
| B. An environment per connection, with a colour | Seen at a glance | One more setting, much like the mode |
| C. Always confirm | Nothing slips through | People click OK without reading |

## Design

### The bar

One line at the top of the content of every kind of tab: data, SQL, structure and relations. Drawn in
one place, `center_pane`, not in each kind of tab.

```
[Pg] Bob-db › shop › public › klant             db.example.com:5432   ⚠ Cautious
[My] Test › shop › klant                        localhost:3306
```

- Left: the driver's icon, the connection's name in bold, and what the tab is about: database, schema
  (PostgreSQL) and table.
- The PostgreSQL database is always there, also in the windows below: the one from the settings, or the
  user's name when none is set, as the server does. Two connections to one server can differ in only that.
- An SQL tab shows the database or schema that is chosen. On MySQL and MariaDB with "(none)" chosen, the
  tab's session can still be in a database, from an earlier choice or a typed `USE`. Then Datadam asks
  the server after each run and shows the answer. Another connection looks the session up in the server's
  process list: a `SELECT DATABASE()` on the session itself would change `FOUND_ROWS()` and `ROW_COUNT()`
  for the user's next statement. Before the first run the bar shows the database from the settings. Without
  any it says "no database" **(call)**. A failure of that question is no error of the run: the bar then says
  "database unknown".
- Right: host and port, and the mode in words with its mark: `⚠ Cautious`, `🔒 Read only`. *Normal* has
  no word **(call)**: the neutral bar with the name is enough.
- *Cautious* gives the bar the orange of the existing warnings, *Read only* and *Normal* a neutral
  background. The text stays readable in light and dark.
- When room is short, first the path is shortened, then the server; the name gives way last, and is
  shortened with `…` but never gone. The mode is never shortened. A tooltip has everything in full,
  only when something was shortened **(call)**.
- A connection without a name shows its `display_name`, which already has the host; the server is then
  not repeated **(call)**.
- The bar shows the saved settings, so a new name or mode is there at once. It does not change while
  connecting, and says nothing about being connected: the tabs do that already.
- The mode badges in the toolbars of the data and SQL tabs go away: the bar has them.

### The tab

`[Pg] klant · Bob-db ⚠ ×`

- The icon, the title and the connection's name; the marks for the mode stay. The name is weaker than
  the title.
- The title of a data tab stays as it is now, with the schema: `public.klant` **(call)**. The sketch
  that the human saw left the schema out; keeping it avoids two tabs that differ only in schema.
- Title and name are each shortened to a fixed width **(call: 200 and 120)**. The tooltip has both in
  full and the server.
- An SQL tab is now called `SQL: Bob-db / shop`, fixed when it opens. It becomes `SQL`, so the name is not
  there twice and is never an old one **(call)**.
- Where a tab is named outside the tab bar (the log, messages about a transaction, and the questions
  before closing or quitting), it is the title with the present name of the connection: `SQL · Bob-db`,
  `public.klant · Bob-db`. Those questions can list tabs of several connections.

### Windows that change data

- **Add, duplicate, edit a row:** below the title, beside the table: the connection's name in bold and
  the server. Always, in every mode.
- **"Delete row?":** "Row id = 12 will be deleted from public.klant on **Bob-db** (shop on
  db.example.com)." On MySQL and MariaDB the table already has the database: only the server follows.
- **"Change data?" and "Change every row?":** the same name and server, also on *Normal*, where only a
  missing WHERE asks.
- On *Cautious* the orange notes stay, and say the name once, not twice **(call)**.
- Long names wrap or are shortened inside the window; buttons stay reachable at 800 × 500.
- Only text is added: no new question, button or step.

### Suggesting *Cautious*

- In the form for a **new** connection, as long as the human has not chosen a mode: when the host is not
  this computer, the mode becomes *Cautious*, and *Normal* again when it is.
- This computer: empty, `localhost` and names that end in `.localhost`, `127.0.0.0/8`, `::1` (with or
  without brackets), and a path to a socket. Spaces and capitals do not matter. No lookup on the
  network.
- With the suggestion the hint below the modes reads: "Reads and writes, but asks before changing data.
  Suggested because this server is not on your own computer."
- One click on a mode, or moving to it with the arrow keys, is the human's choice. So is clicking the mode
  that is already on, or Space on it: that key does nothing there now **(call)**. From then on the host
  changes nothing. Changing the type of database is no choice.
- The form scrolls when it does not fit, with Test, Save and Cancel always in view. At 800 × 500 the hint
  of *Read only* already pushes them away today, and the suggestion makes that common.
- Existing connections, also when their host changes, never get the suggestion.
- A tunnel to production looks local, so it gets no suggestion. The README says so.

## Checks

- Tests: `USE` typed and "(none)" chosen again on MySQL; the names in log, messages and questions; what
  the bar and tab show for each kind of tab and each mode; a renamed connection; two tabs
  with the same table on two connections; shortening with very long names; each window in each mode; the
  list of local hosts; the suggestion, and that a choice ends it, also with the keyboard.
- By eye, in light and dark, at 800 × 500 and larger: the bar in each mode, many tabs, long names, and
  every window.

## Left to the builder

Exact paddings and sizes, how the shortening is divided, and where the helpers live.
