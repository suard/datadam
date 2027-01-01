# Changelog

Do not add a change here, but in a file of its own: see [Changes](CONTRIBUTING.md#changes).

One `## <version>` section per release. The release tool puts that section in the signed update file and
in the draft on GitHub, and stops when it is missing, empty or longer than 8,000 characters. Datadam
shows it as plain text, so Markdown such as `**bold**` or a link appears as you typed it.

## 0.12.0

- After an export of all rows, the log says how long it took, how fast it was, how large the file is, and how much of the time went to waiting for rows and to writing. (by Tim Fennis)
- You can select text in the log with the mouse and copy it with Ctrl+C, or Cmd+C on a Mac. Two clicks select a word or a path, three a line, and Ctrl+A or Cmd+A everything. (by Tim Fennis)
- Allow compression, in the dialog of a MySQL or MariaDB connection, makes exports and large results in SQL tabs faster over a VPN or a slow network. It is off unless you check it, because it is slower on a fast network and more work for the server. (by Tim Fennis)
- Saving a compressed export takes much less time, for a file that is slightly larger. (by Tim Fennis)

## 0.11.2

- After a change of a row that had no answer, the table says that its rows may be old, until you refresh it.
- When a tab loses its session with an open transaction, it also says which database it is back in, when that is another one than before.
- A long notification, such as "Maybe not saved" or "Export failed", shows all of its text. It used to cut off the end, often the reason.
- Cmd+C or Cmd+X, or Ctrl on Windows and Linux, in a text field where nothing is selected no longer stops a Copy all that is still busy.
- Orange text, such as the note that rows are from before what you typed, is easier to read in the light and the dark theme.

## 0.11.1

- Rows with many emoji scroll more smoothly. (by Tim Fennis)
- Rows with rare signs, such as uncommon Chinese ones, no longer make the window freeze at every scroll. The first time such a sign is on the screen can still take a while. (by Tim Fennis)

## 0.11.0

The Database Navigator is calmer, shows more of the tree in less width, and finds a table for you.

- Filter tables: a field above the tree that keeps the tables and views with that text in their name. It only looks in what is loaded, and asks the server for nothing. Ctrl+F, or Cmd+F on a Mac, goes to it from the navigator. Down goes to the first match, and Esc clears it. (by Tim Fennis)
- While you scroll through a database, its row and that of its connection stay at the top. (by Tim Fennis)
- An icon of our own for each type of database, also in the tabs, menus and dialogs: a dolphin for MySQL, a seal for MariaDB and an elephant for PostgreSQL. Databases, tables and views have icons in the same style. (by Tim Fennis)
- The status of a connection is a dot on its icon: green is connected, amber is connecting and red is failed. Without a connection the icon is dimmed. The tooltip of the icon says it in words. (by Tim Fennis)
- The version of the server is at the right of its connection when the whole name fits beside it, and the number of tables and views at the right of each database that is loaded. (by Tim Fennis)
- Lists fold open and closed smoothly, every time, and not only the first time. With animations off everything is there at once. (by Tim Fennis)
- Lines show which connection and database a row belongs to, and a row lights up under the mouse. (by Tim Fennis)
- The scrollbar of the navigator is thin, takes no room, and shows when the mouse is over the tree or the tree scrolls. (by Tim Fennis)
- After Refresh, databases that were open load their tables again, instead of staying at "Loading tables…". (by Tim Fennis)
- An error in the tree takes three lines at most. The tooltip has all of it. (by Tim Fennis)

Thanks to Tim Fennis for all of this.

## 0.10.0

- Paste URL in the connection dialog fills in the fields from a database URL on the clipboard. Ctrl+V (Cmd+V on macOS) does too. (by Tim Fennis)
- When it is not clear what the host in a URL is, or when there is more than one, Datadam fills in nothing and says why. (by Tim Fennis)
- A URL for another server or user never uses the password you had: Datadam asks for the new one. (by Tim Fennis)
- After a URL for a server that is not on your computer, a connection in the mode Normal becomes Cautious. You can change it back. (by Tim Fennis)

## 0.9.0

- Export has a new layout: the formats are in a list, and nothing jumps when you choose another one. It only asks which rows when you selected some. (by Tim Fennis)
- Export can compress the file it saves: check Compress (.gz). A file whose name ends in .gz is always compressed. (by Tim Fennis)
- The progress of an export is easier to read: "exporting… 1,234,567 rows · 12.5 s". The text no longer moves while the numbers count. (by Tim Fennis)
- Datadam says "1 row" or "2 rows", and no longer "row(s)". (by Tim Fennis)
- The note at the right above the rows of a table is no longer squeezed in a window that is just too narrow. (by Tim Fennis)
- Tooltips wait half a second, and close when you click, type or scroll. They stay next to what they are about, and show at most ten lines, so a long value no longer covers its row or the whole window. Copy value in the menu of the cell gives all of it. (by Tim Fennis)

## 0.8.1

- A tab shows only the name of its table. The database is in front again when a table that looks the same there is open from another database. The bar above the tab always shows both. (by Tim Fennis)
- All buttons have the same rounded corners. (by Tim Fennis)

## 0.8.0

Datadam goes on working while it handles a lot of data, long scripts and large values.

- Sorting a big result no longer stops the window. You can go on meanwhile. (by Tim Fennis)
- A table or a result with hundreds of columns scrolls as smoothly as a small one. So do a server with thousands of tables, the Structure tab, the row editor and the window with the row behind a foreign key. (by Tim Fennis)
- An SQL script of a few MB opens, runs and undoes without a pause. A large text goes into the editor in parts: until all of it is there you can scroll, but not type or run it. (by Tim Fennis)
- Typing in a long script is faster. (by Tim Fennis)
- A row with a value of several MB opens at once. The value comes in while you look at the row, and Save waits for it. (by Tim Fennis)
- Datadam reads your SQL before it runs it, without stopping the window. When the settings of the connection change meanwhile, it runs nothing and says so. (by Tim Fennis)
- An error about a long script is there at once. (by Tim Fennis)
- A long text that you paste in WHERE or ORDER BY is first put on one line. Enter waits for that, and then loads the rows. (by Tim Fennis)

Some things work in another way now:

- SQL of more than 64 kB has no colours. (by Tim Fennis)
- When a script gives more results than fit in the line above the rows, you see the buttons around the one you look at. The arrows « ‹ › » go to the others, and Export stays in view. (with Tim Fennis)
- A line in the log is cut after 2,000 characters. Copy in the error above the results gives all of it. (by Tim Fennis)
- In the editor for a new row, or a copy of one, a long INSERT is cut on the screen. All of it is saved. (by Tim Fennis)
- An export to a file that is write-protected is refused. It used to replace that file. (by Tim Fennis)
- When you quit, Datadam first finishes the exports to a file, and says so. Choose Quit anyway to stop them. (by Tim Fennis)

Also better:

- You can close the question about deleting a row while the server is still busy with it. A notification tells how it ended. (by Tim Fennis)
- Cancel stops a save that still waits for a connection. Before, the row was added after all, and twice if you saved it again. (by Tim Fennis)
- When a row was saved but the connection is closed, the table says that its rows are from before the change. (by Tim Fennis)
- When the server closed a session with an open transaction, the next SQL does not run outside of it. Datadam says that the transaction is gone. (by Tim Fennis)
- SQL that still waits for a connection does not run any more when you quit. (by Tim Fennis)
- When you disconnect or change the settings while Datadam is connecting, a late answer of the old server no longer breaks the new connection or asks for a password. (by Tim Fennis)
- When something goes wrong inside Datadam during a run, a save or a connect, it says so. The tab or window no longer stays busy for good. (by Tim Fennis)
- Keys that you hold down, such as Ctrl+Enter, Ctrl+C or Enter in a field, do their work once. (by Tim Fennis)

Still slow: one line of 60 kB or more in the SQL editor, in a value or in WHERE and ORDER BY, and typing in 5 MB of SQL.

Thanks to Tim Fennis for every improvement marked with that name.

## 0.7.1

Datadam no longer says that a change failed when nobody knows.

- When the connection breaks while a row is saved, added or deleted, Datadam says that it is not known whether that was done, and to refresh the table first. It used to say that it failed, so you could add a row twice. (with Tim Fennis)
- The same goes for Commit. Datadam used to say that the transaction was rolled back. (with Tim Fennis)
- And for SQL that can be kept when the connection breaks: a change without an open transaction, a script that commits and, in MySQL and MariaDB, a CALL.
- When you disconnect during such a change, Datadam says at once that it is not known.

## 0.7.0

Tables open, sort and filter without a flash, and you filter them in fields that know SQL.

- When you sort, filter or refresh a table, the rows stay in view until the new ones are there. A refresh stays at the same row, and every tab keeps its place. (by Tim Fennis)
- While the rows are from before what you asked for, Datadam says so. It also says so when you changed WHERE, ORDER BY or the limit and did not press Enter yet.
- What you ask for while a table loads is no longer ignored: it comes right after. (by Tim Fennis)
- Disconnecting ends everything a tab waits for, at once. Rows that still come then are never shown as the answer to what you ask next. When a change ends late, Datadam tells you what is known about it.
- WHERE and ORDER BY are inside their fields, with the colours of SQL, undo, and suggestions with the columns of the table. Tab inserts a suggestion, and goes to the next field when there is none. Enter loads the rows, or inserts the suggestion that you chose with the arrow keys. (by Tim Fennis)
- The query of a table is in the log now, with its number of rows and its time. (by Tim Fennis)
- Copy all and Export take all rows of a table, or all that match WHERE, not only those up to the limit. (by Tim Fennis)
- During an export or a copy of all rows, the number of rows counts up evenly, so you can read it. (by Tim Fennis)
- Closing the tab, or the connection, stops an export or a copy of all rows. The clipboard and the file you would replace stay as they were.
- Before Copy all of a table with more than about 100,000 rows, Datadam asks first, because all of them go through the memory. Export to a file is lighter.
- A comment in WHERE no longer turns off ORDER BY.
- The icon that sorts a column is a button that lights up under the mouse. (by Tim Fennis)
- Numbers are at the right of their column, so they are easier to compare. The row numbers stay in view when you scroll to the right. (by Tim Fennis)
- The popup with all of a value only comes when the value is cut off in its cell. (by Tim Fennis)
- Tabs that do not fit scroll with the mouse wheel, under a thin scrollbar at the top, and the active tab comes into view. (by Tim Fennis)
- Datadam remembers the theme, the font of the tables and the animations you chose in the View menu. (by Tim Fennis)
- A settings file that can't be read is kept under another name, and Datadam says so. One wrong value in it no longer resets the others.
- The monospaced table font is also for the column names. (by Tim Fennis)
- In the menus only one entry lights up at a time, and you can drag from any entry to another. A click on a line or a grey entry does nothing. (by Tim Fennis)

Thanks to Tim Fennis for every improvement marked with that name.

## 0.6.0

The SQL editor helps you write, and big results are there at once.

- Suggestions while you type: tables, columns, functions and keywords that fit, with whole joins from your foreign keys. Tab inserts. Enter does too once you chose one with the arrow keys; otherwise it is a new line. Ctrl+Space opens the list. (by Tim Fennis)
- Undo and redo in the SQL editor, word by word. (by Tim Fennis)
- The first 1,000 rows of a query show at once, and more come while you scroll. This replaces Max rows. To get more the query runs again, so Datadam only does it when that is sure to change nothing, and never by itself in an open transaction. (by Tim Fennis)
- Copy all and Export take all rows of a query, also those that are not loaded yet. When the query can't run again, they take the loaded rows and say so. (by Tim Fennis)
- Copying and exporting a big result is fast, and you can go on working. A file you replace stays as it was when the export fails. (by Tim Fennis)
- When the server refuses your SQL, Datadam marks where the mistake is, and gives a tip for common ones. (by Tim Fennis)
- An open menu in the menu bar follows the mouse, and the Left and Right keys. (by Tim Fennis)
- An icon at the right of each column header shows how it is sorted. (by Tim Fennis)
- A font with letters of one width for the rows of a result, in the View menu. (by Tim Fennis)
- Already since 0.5.0: a script adds Datadam to the application menu on Linux. (by Tim Fennis)

Thanks to Tim Fennis for all of this, and for faster tests and a faster check of every change.

## 0.5.0

You always see which connection you are on, and Datadam no longer ends up on another server.

- Important for MySQL and MariaDB: Datadam could connect to a server on your own Mac instead of the one in the settings, when both accept the same user and password. It now always uses the host and port you set.
- A bar above every tab names the connection, database, table and server. It is orange for Cautious.
- The tabs, the log and messages name the connection too.
- So does every window in which you add, edit or delete a row, or confirm SQL.
- A new connection to a server that is not on your own computer starts as Cautious. You can choose another mode. A tunnel looks like your own computer, so choose Cautious yourself there.
- Existing connections keep their mode: set production to Cautious or Read only yourself.
- An SQL tab on MySQL or MariaDB shows the database it is really in, also after USE.
- When the server closed the session of such a tab, and it would go on in another database, Datadam runs nothing and says so.
- After you change the server of a connection, you refresh old rows before you can change them.
- SQL that was waiting for a connection is not run when its settings changed in the meantime.
- The connection settings scroll in a small window, so Save stays in view.
- The back and forward buttons of your mouse go through the tabs, filters and rows behind a foreign key you looked at.

## 0.4.0

After an update, macOS asks for your keychain password once, not once for each saved connection.

- This time macOS still asks once for each saved password, when you first use it. After that, once per update.
- Choose Always Allow when macOS asks. Otherwise it asks again.
- Saved passwords are now encrypted in a file, and the key to it is in your keychain.
- If you go back to an older version, you have to type passwords again that you used in this one.
- When a saved password is missing or can't be opened, Datadam asks for it. It no longer tries an empty one.
- A database account without a password: leave the question empty once, and Datadam remembers that.
- When a password could not be saved, the settings no longer say that it was, and you can save it again.
- When two connections need a password at once, the second question no longer replaces the first.
- Escape always closes the window on top, and what you typed in the one below stays.

## 0.3.0

See how a row hangs together with rows in other tables, in one picture.

- Right-click a row in a table and choose Show relations. It opens in its own tab.
- On the left are the rows it refers to, on the right the rows that refer to it.
- Click a row or a line to look further, and click again to fold it in. The arrow keys and Enter work too.
- Open table goes to that row in its own table. Right-click a value to copy it.
- A slow table does not hold up the rest: its lookup stops after 10 seconds, and you can try again.
- Foreign keys of an old server no longer stay behind when you disconnect while they are loading.

## 0.2.1

Deleting a connection is safer, and Datadam finds new versions sooner.

- Deleting a connection with an open transaction asks first, as disconnecting already did.
- So does saving changes to a connection, when they need a new connection to the server.
- Saving a connection with only a new name, or without changes, no longer disconnects.
- When you change a connection while it is connecting, Datadam no longer uses the old settings.
- Emptying the password field again keeps the saved password, as the field says.
- A tooltip in the navigator no longer covers an open menu.
- Orange warnings are easier to read.
- The questions about open transactions work with Tab, Enter and Space, and start on Cancel.
- They no longer say "0 transactions", and a very long name stays inside them.
- Datadam looks for a new version every time it starts, and once a day while it stays open.

## 0.2.0

New connections have their own menu, and icons show the type of database.

- File > New connection is now a submenu, with an icon for each type of database.
- The same icons are in the navigator, on the welcome screen and in the connection form.
- A long connection name in the navigator stays on one line.
- The mark for read only or cautious is now before the name, so it stays visible.
- In a menu, Right opens a submenu and Left closes it.

## 0.1.0

The first version you can download, for Macs with Apple Silicon.

- Connect to MySQL, MariaDB and PostgreSQL, with passwords in the keychain.
- Browse databases, tables and their structure, and follow foreign keys.
- Run SQL with a transaction per tab, and edit rows in a form.
- Export results as CSV, TSV, Markdown, JSON, SQL or HTML.
- Update Datadam from the Help menu, or let it update by itself.
