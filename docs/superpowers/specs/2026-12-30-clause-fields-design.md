# WHERE and ORDER BY inside their fields

Status: approved 2026-12-30.

## Why

The data viewer has loose `WHERE` and `ORDER BY` labels next to plain text fields. The filter should
work like the one in PhpStorm: the keyword is in the field, and what you type is coloured as SQL.

## Design

- Each field starts with its keyword: muted while the field is empty, in the keyword colour from the
  first character. It is not part of the text, so it cannot be selected or erased. A click on it puts
  the caret in the field.
- The text has the colours of the SQL editor, for the dialect of the connection.
- Clicking a header still fills `ORDER BY`, and Enter in a field still loads the rows.
- The two fields share the spare width. The "e.g. …" hints go.
- A field is one line. Pasted line breaks become spaces. A paste of several lines with a `--` or `#`
  comment is refused, because on one line the comment would swallow what follows.
- Undo and redo work as in the SQL editor.

- Tab and Shift+Tab go through the two fields and Limit, then to the rows or the navigator.
- Suggestions as in the SQL editor, added later the same day: the core reads the text as a part of
  `SELECT * FROM <table>`, so it knows the columns. Words that start another clause, such as `LIMIT`,
  are not suggested, except in a subquery. The names load once someone uses a field.

Not included: filter and sort icons, and history menus.

## Approaches

- **iced's `text_editor` on one line (chosen):** has highlighting, and only its public API is needed.
  Its caret ignores horizontal scrolling, so it is laid out as wide as its text, and a wrapper clips
  it and shifts it to keep the caret in view.
- Coloured text over a `text_input`: its caret has the colour of its text, so hiding the text hides
  the caret. Caret, blinking and scrolling would have to be rebuilt from iced's internals.
- The keyword as a part of the text: every edit, paste and selection would have to protect it.

## Left to the builder

Spacing, the smallest width of a field, and the exact wrapper, checked in screenshots in the light and
dark theme.
