# SQL autocomplete: suggestions that know the schema and the query

Points marked **(call)** were filled in by the writer, not said by the user.

## Intent

Writing SQL in Datadam means remembering names, or looking them up in the
navigator. The editor should suggest tables, columns and SQL while you type,
from the real schema, and fitting the place in the query. It has to feel like
a part of the editor, not something put on top.

## Goals

- The right suggestion is first, or close to it, after one or two letters.
- It knows the query: after `FROM` tables, after `o.` the columns of `o`.
- It never gets in the way: typing goes on as if it is not there, and nothing
  waits for the database.
- MySQL, MariaDB and PostgreSQL, each with its own quoting and keywords.

## Non-goals

- A language server. Those we found that cover both dialects run as a separate
  program with a connection and password of their own.
- Checking or formatting SQL, renaming, hover, go to definition.
- **(call)** Suggesting values from the rows.
- **(call)** Names from another connection.

## Anti-goals

- A popup that takes a key you meant for the text.
- A list full of keywords that hides the one column you wanted.

## Behaviour

### Opening and closing

- It opens while typing a word, and right after the `.` of a known name. Also
  right after `JOIN ` and `ON `, when a foreign key gives a suggestion there.
- Ctrl+Space opens it anywhere, also without a word. **(call)** On macOS that
  often switches the input source, so Alt+Escape does the same everywhere.
- **(call)** It does not open by itself in a string, comment or number, after
  pasting, while text is selected or while an input method composes.
- **(call)** It does not open where you make up a name: after `AS`. Behind a
  table or a column a word can be an alias or a keyword: there it opens only
  for keywords, and for most of them after two letters.
- It closes on Escape, when nothing matches, when the caret leaves the word, on
  a click elsewhere, and when the tab, the pane or a window on top changes.
  After Escape it stays away until the next word.
- **(call)** It closes when the only suggestion is what is already there.

### Keys

- Up and Down choose, and go round at the ends. Page Up and Page Down go one
  page.
- Tab and Enter insert. **(call)** Enter only does that when the word is not
  complete yet or you chose with the arrows: `ORDER BY id` and Enter gives a
  new line. So does Enter when nothing of the word is typed yet.
- Every other key goes to the editor. Ctrl+Enter still runs, with the popup
  open too.
- With the mouse: a click inserts, the wheel scrolls the list, and the editor
  keeps the focus.

### What is suggested

| Place | First | Then |
|---|---|---|
| start of a statement | `SELECT`, `INSERT INTO`, `UPDATE`, … | |
| after `FROM`, `JOIN`, `UPDATE`, `INTO` | tables, CTEs | databases / schemas |
| after `database.` | its tables | |
| after `alias.` or `table.` | its columns, in table order | `*` in a select list |
| in `SELECT`, `WHERE`, `ON`, `GROUP BY`, `HAVING`, `ORDER BY` | columns of the tables in this query | aliases, functions, keywords |
| after `JOIN` | tables with a foreign key to or from one in the query | other tables |
| after `JOIN t` … `ON` | the whole condition: `c.id = o.customer_id` | columns |
| in `INSERT INTO t (`, after `UPDATE t SET` | the columns of `t` not there yet | |

- The whole statement counts, also what is after the caret: in
  `SELECT | FROM orders` the columns of `orders` are there.
- A subquery sees its own tables first, then those around it. A CTE or a
  subquery with an alias offers the columns it selects, as far as they have a
  name.
- **(call)** `SELECT` without a `FROM` offers no columns: those of all tables
  together are noise. Ctrl+Space does give them, with their table.

### Matching and order

- Upper and lower case are the same. `cid` and `cust` both find `customer_id`:
  the letters have to be there in order, and count for more at the start of a
  part (`_`, or a capital letter). The matching letters are coloured.
- First the place in the query, then how well it matches, then what was
  inserted before in this session, then the order of the table. **(call)**
  Nothing about that is saved.

### What is inserted

- The word around the caret is replaced, also the part behind the caret.
- A name is quoted only when it has to be: a reserved word, a space, or a
  capital letter in PostgreSQL. In quotes you opened yourself it closes them.
- A column gets its alias in front when two tables in the query have it.
- **(call)** Keywords follow your own: capitals, unless the last keyword you
  typed is in lower case.
- **(call)** A function gets `()` with the caret between them. No other
  suggestion adds something you did not see in the list.

### The look

- Below the word being typed, and it stays there while you type. Above the
  line when there is no room below. Always inside the window.
- A coloured tile for the kind (T, C, PK, FK, A, J, F, K), the name in the
  font of the editor, and at the end its table and type.
- Below the list: what the chosen one is. A column with its type, key and
  comment, and where a foreign key goes; a table with its rows and comment.
- Eight lines. It slides in within 100 ms, and not at all with animations off.
- **(call)** While names load, the list shows what is known, with a spinner
  below it. New names come in without moving the chosen line. When loading
  fails the popup says so there, and typing goes on. No toast.

## Undo

iced's editor has no undo at all. A suggestion that goes wrong could then only
be repaired by hand, and that alone makes people distrust it. **(call)** So
undo and redo come first, for everything in the SQL editor: Ctrl/Cmd+Z and
Ctrl/Cmd+Shift+Z (and Ctrl+Y). Typing is undone per word, an inserted
suggestion or a paste in one step. 200 steps per tab.

## Approaches

**Where the knowledge is** (picked: 1)

1. *Our own, on the tokenizer we have.* It already reads unfinished text in
   both dialects. We look for clauses and tables, not for a whole grammar.
2. *A parser such as sqlparser-rs.* It gives up on unfinished SQL, which is all
   we have while someone types.
3. *A language server.* See the non-goals.

**The popup** (picked: an overlay of our own around the editor)

`ui/caret_popup.rs` and its tests are there already, to be sure that it works.
iced does not give the caret of its editor, but tells it to input methods in
every frame; the widget reads it there. It gets the mouse before the editor
does, so a click does not take the focus. A layer in the main `stack`, like the
peek window, would be a frame late and would take the focus.

## How

- `domain/reserved.rs`: the reserved words of a dialect, to know which names
  need quotes. Checked against the real servers in the integration tests.
- `domain/schema.rs`: the tables and columns of one database.
- `usecase/complete/`: plain Rust, without UI.
  - `tokens`: the statement at the caret, in tokens that know their depth.
  - `scope`: the place in the query, and the tables, aliases and CTEs that can
    be seen there.
  - `resolve`: from those to the real tables, and the columns of a subquery.
  - `candidates`: place and schema → suggestions.
  - `words`: the keywords and functions in the list.
  - `matching`: letters → score and the parts that match.
- `usecase/schema_cache.rs`: like the `FkCache`, and cleared together with it.
- A new method on `Database`: `columns(database)`, all columns of all tables in
  one query on the catalog, for both adapters. PostgreSQL reads `pg_attribute`.
- Loaded when a SQL tab opens or gets another database, and when a query names
  one that is not known yet. Never per key. Answers carry the `round`, as for
  foreign keys.
- After DDL in a SQL tab the names are loaded again, and the old ones stay
  until then.
- `app/completion.rs`: opens, chooses, inserts. `App::escape` closes the popup
  first. `app/edit_history.rs`: undo and redo.
- Fast enough to do on every key: under 5 ms in a release build, for 2,000
  tables with 40,000 columns and a script of 2,000 lines. Only the statement at
  the caret is looked at in detail.

## Testing

- Core: a table of queries with `|` for the caret, and what comes first. For
  both dialects, and with broken SQL at every position: it never panics.
- Matching: order, and that the coloured parts are the right ones.
- Adapters: `columns` on real servers, with odd names and generated columns.
- App: every key in the list above, with and without the popup; focus; late
  answers; Escape with a window on top; undo of an insert.
- A test that measures the speed on the big schema, with ample room, so that it
  does not fail on a slow machine.
- By hand in the real app: both themes, a long line that wraps, two screens
  with different scaling, an input method.

## Order of work

Undo and redo first, as a commit of its own. Then the suggestions in one piece:
tables, columns, joins, CTEs, subqueries and functions share the same scope, and
half of them would feel broken.

## Left to the builder

Names, exact sizes and colours (within the existing style), the weights of the
matching, which keywords and functions are in the list.
