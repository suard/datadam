# Changelog

One `## <version>` section per release. The release tool puts that section in the signed update file and
in the draft on GitHub, and stops when it is missing, empty or longer than 8,000 characters. Datadam
shows it as plain text, so Markdown such as `**bold**` or a link appears as you typed it.

## Unreleased

- Right-click a row in the data viewer and choose Show relations to see it in one picture with the rows it refers to and the rows that refer to it.
- Click a row or a line in that picture to look further. Arrow keys and Enter work too.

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
