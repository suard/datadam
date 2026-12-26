APPROVE (round 2, pin 13922ee; round 1 on 58c7343 was CHANGES_REQUESTED)

# Review: U4 connection dialog and row editor, round 1 (reviewer-2)

Factory: a08e169-dirty. Baseline `dc623a6`, pin `58c7343cb25e524140cbca1ab324258d409a5ad6`, reviewed in my own clone.
One should-fix (F1) blocks. The rest is good; with F1 fixed I would merge it.

## Checks on the pin

- `cargo test --workspace`: 289 passed, 0 failed. This includes 11 MySQL integration tests that skip without a server.
  I did not run those against a server: the diff does not touch the adapter.
- `cargo clippy --workspace --all-targets`: no lints. `cargo fmt --check`: clean.
- The repo has no CI config to mirror. I did not run the app by hand; PostgreSQL is not in `ALL` until U5.

## Should-fix (blocks)

### F1. Duplicating a row writes the text `[BLOB 3 bytes]` into a column whose type is a domain over `bytea`

- **Where:** `crates/datadam/src/ui/row_editor.rs:202-240` (`loaded`), with `crates/datadam-core/src/usecase/rows.rs`,
  `for_column`: `c.column_type == "bytea"`.
- **Input:** `CREATE DOMAIN blob3 AS bytea; CREATE TABLE b(id serial PRIMARY KEY, v blob3)`, a row with
  `v = '\xDEAD01'`, then Duplicate row and Add row.
- **What happens:** `format_type` gives `blob3`, so the field counts as writable. The result's column type is
  the base type `bytea` (seen with `\gdesc` on 17), so by spec 5.2 the cell is `Cell::Binary`. `loaded` turns
  that into the label `[BLOB 3 bytes]`, and the copy sends the label as the value:
  `INSERT INTO "s"."t" ("c") VALUES ('[BLOB 3 bytes]')`. PostgreSQL accepts this as valid `bytea` input and
  stores the 14 characters `[BLOB 3 bytes]`. There is no error. When editing, the label is an editable text field.
- **Should:** behave as `bytea` does: read-only, and left out of a copy.
- **Suggested change:** let the loaded cell decide too. At the start of the loop in `loaded`, over `&mut self.specs`:
  `spec.binary |= matches!(cell, Cell::Binary { .. });`. I tried this: both cases come out right and the
  `datadam` crate's tests stay green. Add a test for duplicate and for edit.
- **Also covered by it:** a value that is not UTF-8, which spec 5.2 makes `Cell::Binary` in any column.
- **Effect on MySQL:** the same line also locks a MySQL cell that arrives as `Cell::Binary` in a column not
  named as binary (from reading `convert_value`: text that is not UTF-8, for example). Today a copy
  writes the label there as well. I think that is right for both, but it does change MySQL. If the orchestrator
  wants MySQL strictly untouched, limit the line to `Dialect::Postgres`.
- **Evidence:** the preview comes from a probe test on the pin, the stored bytes from PostgreSQL 17, the
  `Cell::Binary` from spec 5.2 and dev-1's unfinished `run.rs` (`*ty == Type::BYTEA`). Not run end to end, as U3 has not landed.

## Nits (do not block)

- **N1.** `row_editor.rs`, `checkbox`: a boolean that is NULL, with only the NULL box unticked, shows an unticked
  checkbox but previews and sends `SET "c" = ''`. PostgreSQL refuses it: `invalid input syntax for type boolean: ""`.
  Nothing wrong is written, and clicking the checkbox twice gives `false`. Expected: `false`. The path is older than this diff.
- **N2.** `row_editor.rs:267`: a default that is an expression shows as unticked although it yields true.
  `DEFAULT 1::boolean` comes back as `(1)::boolean`, `NOT false` as `(NOT false)`. The note next to it does show the
  expression, and the row gets the right default. `DEFAULT 't'` comes back as `true`, so usual defaults are right.
- **N3.** `row_editor.rs:257`: the doc comment line was not wrapped again after the edit.

## Existing gap, for a follow-up ticket

`rows.rs:258` (unchanged here, MySQL too): duplicating a row that holds an empty string leaves that column out, so the copy
gets the column's default. With `DEFAULT 'x'` the copy holds `x`, not the empty string the user saw. The preview shows the
column missing. It sits next to the already recorded follow-up on copying generated columns.

## Spec axis: what I verified

- **Type names, on `postgres:17-alpine`:** I compared `format_type` for 34 column types with the rules. These match exactly:
  `boolean`, `date`, `time[(n)] without time zone`, `timestamp[(n)] without time zone`, `bytea`, `text`, `json`, `jsonb`, `xml`.
  Types with a time zone and arrays (`timestamp(3) without time zone[]`) stay text. User types that look like built-in ones do
  not collide: `checkpoint`, `"boolean"`, `"Date"`, `public.date`, `public.text`, `date_range`.
- **Domains** show their own name. Over `boolean` or `timestamp` they become a text field, which is safe. Over `bytea`: F1.
- **Untouched values stay untouched:** 14 values (line endings CR, LF and CRLF, trailing newlines, tabs, spaces, U+2028) in
  `text`, `jsonb` and `character varying` gave no edit after loading.
- **Picker:** `infinity`, BC dates, years above 9999 and `24:00:00` do not parse, so the picker leaves the field alone until the
  user picks something. From reading the code.
- **Connection dialog:** port and user follow only when they hold the old type's default. Host, password, database, TLS and mode
  are never touched. Choosing the same type again changes nothing. A typed value equal to the old default is replaced, as the spec says.
- **One dialect:** `RowEditor::new` builds the specs itself, and `with_specs` is private. `with_dialect` is gone.
- **Toolbar:** "Schema:" for PostgreSQL only.

**MySQL unchanged:** the type rules moved into a `Dialect::MySql` arm with the same text. `bool_text` gives `1` and `0`, and the
label and the `(optional)` hint are the same. In `tests/row_input_app.rs`, `tinyint(1)` and `datetime` now go through `for_column`
and give the same field specs that were written out by hand, and every expected value is unchanged. The fixture is stronger, not weaker.

## Standards axis

No blocking findings. Placement follows ARCHITECTURE.md (rules in `usecase`, UI tests in `crates/datadam/tests`). Commits follow
the style of `git log`, as the dev rules ask, with a reason and `Refs:`. The dialect is matched in both `InputKind::of` and
`for_column` (possible Repeated Switches); with two short arms that is fine. The extra files are accepted in decisions.md.

**Merge danger:** two-way door, small blast radius. PostgreSQL is out of reach until U5, so F1 cannot hit a user before then.

My container `dd-reviewer-2-postgres` and my clone are removed.

# Round 2: delta `58c7343..13922ee`

**APPROVE.** Pin `13922ee7c87a3789580254de7b25a11f1f967b95`, one commit, only `crates/datadam/src/ui/row_editor.rs`.
I would merge it. No new findings.

## Checks on the pin

- `cargo test -p datadam -p datadam-core`: 275 passed, 0 failed. Clippy on both crates with `--all-targets`: no lints.
  `cargo fmt --all --check`: clean.
- Left out: the tests of `datadam-mysql`, which the delta does not touch. Not run against a server in this round.

## Findings from round 1

- **F1 fixed.** For PostgreSQL, a loaded `Cell::Binary` now sets `spec.binary` before the copy check. So a domain over `bytea`
  and a value that is not UTF-8 are read-only when editing and left out of a duplicate. The view tests `binary` before the
  multi-line editor, so a `text` field locked this way shows the label and cannot be typed in. Tests cover edit and
  duplicate, for `blob3` and `text`.
- **N1 fixed.** Unticking NULL on an empty boolean gives `false`, as the checkbox shows. Ticking NULL again is "unchanged", an
  earlier value comes back, and when adding or duplicating a row empty still means the default. The first three and adding a
  row are tested; duplicating follows the same branch.
- **N3 fixed.** N2 stays, as decided.

## MySQL unchanged

Both new branches require `Dialect::Postgres`, and no existing test or expected value changed. The MySQL variant of F1 is a
recorded follow-up in decisions.md.

## Known limit, accepted

As dev-2 notes, a NULL value or a new row does not reveal that a domain is binary, so that field takes text. PostgreSQL then
reads what the user typed as `bytea` input. The user sees exactly what is sent, and no label is written, so this is not a finding.

My clone is removed; I started no container in this round.
