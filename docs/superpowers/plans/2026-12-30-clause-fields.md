# WHERE and ORDER BY fields: implementation plan

**Goal:** the keyword sits inside its field, and the text is highlighted as SQL.

**Spec:** [the design](../specs/2026-12-30-clause-fields-design.md). Built in one session; the design was
approved together with going ahead.

## Constraints

- Only iced's public API. All state changes go through `App::update`.
- Rules about SQL text are in `datadam-core` and take a `Dialect`.

## Tasks

1. **One line of SQL.** `sql::on_one_line(dialect, before, text) -> Option<String>` in `domain/sql.rs`:
   the pasted `text`, that goes behind `before`, with its line breaks as spaces. `None` when a line
   break matters: after a line comment, or in a string or quoted name. Unit tests for both dialects.
2. **State.** `app/clause.rs`: `ClauseText` (the editor's content and an `EditHistory`), `Clause` and
   `ClauseEdit`. `DataTab::filter` and `order_by` become a `ClauseText`; `Message::Clause` replaces
   `Filter` and `OrderBy`. Header sorting, opening a filtered table and back/forward set the text as
   one step that can be undone.
3. **Widget.** `ui/clause_input.rs`: border, keyword, and the editor laid out as wide as its text,
   clipped and shifted. Tests in `tests/clause_app.rs` drive a window: typing, Backspace at the start,
   Enter, undo, a click on the keyword, a click elsewhere, dragging, colours, and a filter longer than
   its field.
4. **Finish.** README, ARCHITECTURE and screenshots in both themes; all tests and clippy.

## Review focus

- A filter longer than its field: the caret stays in view, at both ends, and clicks land right.
- A press to the right of a field, where the wide editor continues out of sight: not a click in it.
- A line break in a value from a key filter: kept, because it is a part of the value.
- Moving the caret in `ORDER BY` after a header click: the sort arrow stays.
- Up and Down in a field still move in the grid, and Tab still changes the pane.
