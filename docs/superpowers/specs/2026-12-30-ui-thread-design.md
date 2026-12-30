# Nothing heavy on the UI thread

Status: approved by the human on 2026-12-30. The human chose approach B. Decisions marked
**(call)** are the writer's proposal.

## Why

The human wants the window to never lag, "no matter how slow the db is or how big the in memory data
is", and wants an architecture that makes it very difficult to break that again.

Database, keychain and update calls already run off the UI thread, through `Worker`. What is left is
work that grows with the data, two small file writes, and a rule that nothing enforces.

**Later that day** `main` got ten more pull requests, and this document was brought up to date with
them. #12 and #4 already share rows behind an `Arc`, make the text of a copy or export on another
thread, and write a whole export through a temporary file. They also added new work on the UI thread:
see the last rows of the table under "Measured". What the human chose did not change.

## Goals

- No `update` and no build of a frame does work that grows with the number of rows, columns, tables or
  characters, beyond what is on the screen and the exceptions listed under "Limits".
- Budget: 4 ms for one `update` or one frame build, in a release build at the sizes under "Checks".
- Doing it wrong mostly does not compile. What the compiler can't see, clippy or a test catches.

## Non-goals

- Faster queries, sorts or exports. They may take as long; the window keeps working meanwhile.
- A highlighter of our own that colours in the background. The human: "something we might do later".
- A limit above 1,000,000 rows.
- Debug builds within the budget. They are 3 to 25 times slower.
- Changing the look, apart from the busy states below.

## Anti-goals

- The read-only and cautious modes must not get weaker: nothing may reach the server that is refused
  or asked about today.
- No lost settings: a save that was started is on disk before Datadam quits.
- No answer shown for data that is no longer there.

## Approaches

| Way | For | Against |
|---|---|---|
| A. Move the work, add lints | Smallest | Lints don't see a loop over a million rows |
| **B. A, plus types that guard it** (picked by the human) | A sort in `update` does not compile | Everything that reads `rs.rows` changes, tests too |
| C. All app logic on a thread of its own | Strongest separation | Every click is a round trip; close to a rewrite of the app crate |

## Measured on 2026-12-30

Release build, the human's machine, 10 columns, short values. Frames are without drawing.

| On the UI thread today | Time |
|---|---|
| Sort 100k / 1M rows | 260 ms / 2.6 s |
| Free the old result of 1M rows | 150 ms |
| Analyse 1 MB / 5 MB of SQL before a run | 61 ms / 328 ms |
| Save `connections.json` | 12 to 28 ms |
| Frame: 200 columns | 3.7 ms |
| Frame: 2,000 / 10,000 tables in the navigator | 4.4 ms / 36 ms |
| Explain an error of 256 kB / 1 MB of SQL | 18 ms / 69 ms |
| Each frame with that error in view | 3.6 ms / 14 ms |
| Type a letter in 256 kB / 1 MB of SQL (finds suggestions) | 5.4 ms / 17 ms |
| Enter or undo in 1 MB of SQL | 1.7 ms |
| Type a letter after `FROM` with 10,000 tables | 2.2 ms |
| Compare 100k rows with those of the same query with more rows | 4.5 ms |

Text in iced's editor (`text_editor::Content`):

| Way | 64 kB | 1 MB |
|---|---|---|
| `Content::with_text` | 62 ms | 951 ms |
| One paste into an empty `Content` | 3.3 ms | 787 ms |
| Pastes of 16 kB each | not measured | 13 ms in total, 0.3 ms at worst for one |

5 MB in pieces of 16 kB: 63 ms in total, 1.4 ms at worst. `with_text` on another thread is **no**
solution: it holds iced's global font lock, and a small text on the UI thread waited 830 ms for it.

## Design

### 1. The app has no ports

- A new crate `datadam-worker` holds `Worker`, `Request`, `Response` and `DriverConnector`. It depends
  on `datadam-core` and tokio, not on iced.
- `Worker` gets all of `Ports`. `App::new` gets a `Worker` and the values read at the start: the
  connections, their location for the log, the settings, and whether updating is blocked. `App` and
  `Updates` hold no `Arc<dyn …>`.
- `before_start` and the first loads run before the window opens, called by `main.rs`. They may block.
- The app's library no longer uses tokio directly.

### 2. `Rows`

`ResultSet::rows` becomes a type `Rows` in `datadam-core`, with private fields: the rows behind an
`Arc`, and optionally an order (a list of row numbers). A clone is cheap. `QueryState` keeps its
`Arc<ResultSet>` around it.

- Anyone may ask: the length, one row, a window of rows with a maximum size, and the widest number of
  characters of each column. The last is worked out once when the `Rows` is made, from the same 200
  rows and 60 characters as `column_widths` uses now. **(call)** So widths stay put when sorting.
- Going through all rows needs `&OffUi`. There is no `Deref`, `IntoIterator` or public field around it.
- `OffUi` is a token without data that can't be cloned or sent to another thread. A worker job gets a
  reference to it. One function in the core makes it. Clippy forbids that function, with one `allow`
  in the worker. The fakes in `testing.rs` have their own way to it.
- Sorting gives a new `Rows` with the same data and another order. "Off" is the same data without an
  order, so it is immediate. `QueryState::natural` goes away.
- `export`, `export_to`, `Exporter::part` and `row_to_tsv` need the token.
- **Freeing:** a `Rows` that came from the worker carries a sender. When the last one goes, its data
  goes to a thread of the worker that frees it. The names of a database (`Schema`) go the same way. Without a receiver it is freed in place. Quitting
  does not wait for it.

### 3. Jobs on results

Sort, copy and export are requests to the worker with a cheap clone of the `Rows`, also for small
results: one path **(call)**. The app starts no threads or blocking tasks of its own.

- **Sort (SQL tabs; data tabs keep sorting on the server).** The old order stays on screen and usable.
  The clicked header shows the new arrow at once, with a busy sign after 150 ms **(call)**. When the
  answer comes, the rows are swapped, the selection is cleared and the grid scrolls to the top, as
  now. Clicks meanwhile count from the arrow that is shown. One sort per tab runs at a time; then the
  last one asked for starts, if it is another. An answer for an older `generation` is dropped.
- **Copy** (cell, row, selection, result). "Copied" shows once the text is on the clipboard. A newer
  copy wins: the text of an older one is dropped. The number of characters is counted in the job. The
  context menu no longer makes the text of the row for each frame.
- **Export.** Save asks for the file first and makes the text after that. The job keeps its own
  `Rows`, so a new result in the tab does not matter. The dialog closes at once, as now. A line in the
  log says that the export started **(call)**. The worker writes the file, through the port that the
  export of all rows uses already. One port, so one way to treat an existing file.
- **Export preview** is made on the UI thread from at most 10 rows, 50 columns, 200 characters of a
  value and 16 kB in total **(call)**, with an "…" where it is cut.
- **More rows** while scrolling: the worker says whether the old rows are still the first ones.

There is no cancel button for these **(call)**.

**Quitting** (also a restart for an update, and a macOS logout) finishes a running export first; picked
by the human. This also goes for an export of all rows, which asks the server again. That server may
never answer, so a button "Quit anyway" is there from the start **(call)**. The window stays open with
"Finishing export…". The worker writes to a temporary file in
the same folder and renames it when it is complete, so there is never half a file under the chosen
name. If the export fails, quitting stops and the error is shown **(call)**. A sort or a copy is
dropped, and may not keep the process alive after the window closed.

### 4. SQL before a run

Run sends the text, the cursor, the selection, the mode and the dialect to the worker, which picks the
statement and analyses it. The answer has the decision (`decide_run`) and what the transaction rules
need, so `begins_before` and `after_run` don't parse the script again on the UI thread.

- This happens before anything is sent or connected. The tab is "analysing" meanwhile, a state of its
  own **(call)**: Run is disabled, and the old result, selection and error stay on screen. They only
  go when the run starts, as now, so nothing changes when there is nothing to run or the user says no.
- The analysis is of the text as it was at the click, and exactly that text is run.
- If only the mode (Normal or Cautious) changed before the answer, the stricter of the two counts: what
  would have been asked about at the click is still asked about. If settings changed that need a new session (such as the server, the user or
  read-only), nothing is run and the user is told: the SQL was meant for what they saw. After closing the tab, a Disconnect, deleting the connection or
  quitting, the answer is dropped: nothing runs, and nothing connects again.
- Whether a query can run again for more rows (`Ran`) comes from the same analysis.

**An error** is explained in the worker, and the lines of SQL to show with it are picked there too. The
view only draws them.

`last_sql` is cut to its line before it is drawn. The box with the error of a query keeps its look and
its lines, up to 4,000 characters; beyond that it ends with an "…" **(call)**.

### 5. Text in editors

One helper is the only way to put text in a `Content`. It pastes pieces of 16 kB, cut at a character
and never within `\r\n` or `\n\r`, then puts the cursor at the start (or after a paste by the user, at its end).

- Up to 256 kB goes in within one `update`. More continues with the next message. Until it is complete
  the editor takes no edits and can't be run **(call)**.
- A new editor gets at most 4 kB before it has been on screen once: until then it has no height, and iced
  shapes every line. The rest follows right after, so a larger text appears a frame later.
- An edit that would move or remove very many lines, such as deleting all of a large text, starts from an
  empty editor instead, which the new text then goes into in pieces.
- Undo remembers a paste as one step, and undo and redo put large text back in pieces too. The history
  holds the whole text at once; only the editor follows in pieces.
- Used for the SQL editor, the DDL, the export preview, the fields of the row editor, and a paste by
  the user, which reaches the app as an `Edit::Paste` action.
- Clippy forbids `Content::with_text` in the app.
- The row editor stays in its loading state until all fields are filled. A value is never saved from
  a field that is not complete.

**SQL preview of the row editor** (picked by the human): a value longer than 200 characters is cut
there, with its real length behind it: `'Lorem ipsum… (10,485,760 characters)'`. The table, the columns
and the values of the key are never cut, and the whole value is in its field. What is saved is never
made from the preview. The preview, and which fields changed, are worked out when a field changes, not
per frame, and without copying the values that did not change.

**Colours** (picked by the human): a SQL text above a certain size is shown without syntax colours,
because iced colours everything up to the line in view in one go. The builder sets that size by
measuring: the largest at which colouring the whole text fits the budget. At or below it nothing
changes. Text that gets smaller again gets its colours back.

**Suggestions** stay on the UI thread: an answer that comes later could change what Enter or Tab does
between two keys. They only have to read the statement at the caret into words, and find out quickly
where it starts, without making a word of everything before it. What is suggested does not change.

### 6. Only what is in view

- **Grid:** also builds only the columns in view plus two at each side, in the header as well. Widths
  come from `Rows`. The checks on long values stop counting at their limit.
- **Navigator:** builds only the lines in view plus ten above and below. Long runs are databases and
  tables, all `ROW_HEIGHT` high. Other lines (errors, notes) keep their own height and their full
  text. The arrow keys and `reveal_selected` work from line numbers, not from a list of cloned nodes.
  The list of lines may be made again when connections, tables or `expanded` change, not per frame.
- **Foreign key links** of a result are worked out when the result or the known keys change, not per
  frame. The same goes for the list of databases in the toolbar.
- **Structure tab, row editor and peek window** have a line per column. They are measured at 1,000
  columns; one that is over the budget gets the same treatment as the grid.
- The row graph has its own limits (200 blocks, 50 lines) and is measured at those. If it is over the
  budget, that is a follow-up of its own **(call)**.

Keyboard, selecting by dragging, tooltips, scrolling and animations keep working as they do.

### 7. Saving the two files

`connections.json` and `settings.json` are saved by the worker, each with a number that goes up. The
worker writes one at a time and skips one that is older than what it wrote last. Quitting and the
restart after an update wait for the last save. A failed save is in the log, as now, and also shows an
error toast **(call)**, since "Connection saved" was already shown.

### 8. Guards

| Mistake | Caught by |
|---|---|
| Calling the database, keychain or a store from the app | the compiler: the app has none |
| Going through all rows in `update` or `view` | the compiler: no `OffUi` |
| Making an `OffUi` in the app | clippy, `disallowed-methods` |
| `std::fs`, `File`, `thread::sleep`, processes, sockets, `block_on`, `Content::with_text` in the app | clippy, in a `clippy.toml` of the app crate |
| A loop with `row(i)`, or too many widgets | the counting tests |

CI already runs clippy with `-D warnings`. `ARCHITECTURE.md` gets the new rules: invariant 5 loses its
exception for the two files and covers heavy calculations too.

## Limits

- Reading the whole text out of an editor (Run, and Save in the row editor) stays on the UI thread. It
  is a plain copy: 0.55 ms for 1 MB. Undo does it for every edit as well, so typing is within the budget
  up to 1 MB of SQL and a bit over it at 5 MB: measure and report that. A second copy of the text to avoid it is not worth it **(call)**.
- Rust can't prove that code is fast. A new kind of slow loop over other data is only caught by a test
  that has that data.
- Putting a finished text on the clipboard happens in iced, on the UI thread. That is not measured. Try
  it with 1M rows on Linux and macOS, and report the result to the human.
- One very long line is laid out as a whole by iced when it is in view. Not measured either: measure
  it, and report it if it is over the budget.

## Checks

- **Counting tests (CI).** In test builds `Rows` counts the cells it hands out, and the navigator and
  the grid the lines and cells they build. A test sends every kind of message and builds a frame, with
  1,000 and with 100,000 rows, and wants the same count. The same with 200 and 1,000 columns, and with
  100 and 10,000 tables and databases.
- **Timing (by hand, `#[ignore]`).** A release test that prints and checks the budget: 1M rows × 10
  columns, 1,000 × 1,000, 10,000 tables, 5,000 databases, 5 MB of SQL
  (typing in 1 MB), a row with a 10 MB value.
- **Compile-fail.** A doc test shows that going through all rows without a token does not compile.
- **Behaviour.** Sort clicked again during a sort, and a new result during a sort. Two copies that
  finish in the other order. Two saves that arrive in the other order. Quit right after a save, and during an export that works or fails. The
  mode set to read-only, or a Disconnect, during the analysis. A tab closed during each kind of job.
- Existing tests keep their meaning. Only how they make rows and wait for answers may change.

## Order

Everything goes in one pull request (the human's choice). Each step leaves `cargo test --workspace`
and clippy green.

1. `datadam-worker`, `App` without ports, the two files saved by the worker.
2. `Rows` and `OffUi`; sort, copy, export and freeing.
3. SQL analysis in the worker; the editor helper.
4. Grid, navigator and the other views.
5. What is left of the clippy rules, the counting and timing tests, and `ARCHITECTURE.md`. Rules and
   counting tests for an earlier step come with that step where they can.

## Left to the builder

Names, module layout, how messages are tagged, the way the navigator finds its lines, and the data
structure for the order and the analysis.
