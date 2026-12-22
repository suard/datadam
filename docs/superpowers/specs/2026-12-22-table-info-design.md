# Table properties ("Info") — design

## Intent

You want to see a table's properties, most of all how many rows it has,
without writing SQL. Today the only place is a hover tooltip in the navigator
(engine, estimated rows, comment), which is easy to miss and can't be copied.

## What gets built

**A fourth view, "Info", in the Structure tab** (next to Columns, Indexes and
DDL). It shows a two-column list of property names and values:

| Property | Source (`information_schema.TABLES`) | Shown as |
|---|---|---|
| Type | `TABLE_TYPE` | Table / View |
| Rows | `TABLE_ROWS` | `≈ 1,204 (estimate)`, plus a **Count exactly** button |
| Data size | `DATA_LENGTH` | `12.4 MiB` |
| Index size | `INDEX_LENGTH` | `3.1 MiB` |
| Average row | `AVG_ROW_LENGTH` | `214 B` |
| Next auto increment | `AUTO_INCREMENT` | `278210`, or `—` |
| Engine | `ENGINE` | `InnoDB` |
| Row format | `ROW_FORMAT` | `Dynamic` |
| Collation | `TABLE_COLLATION` | `utf8mb4_unicode_ci` |
| Created | `CREATE_TIME` | `2025-03-14 10:21:07` |
| Last updated | `UPDATE_TIME` | date, or `—` (InnoDB often leaves it empty) |
| Comment | `TABLE_COMMENT` | text, or `—` |

- Missing values (NULL, views without sizes) show `—`.
- Each value can be copied from the cell context menu ("Copy value").
- **Count exactly** runs `SELECT COUNT(*)` on the table, shows a spinner while
  it runs, then `1,231 (counted at 14:03)`. It is a read, so it is allowed in
  every connection mode. The estimate stays visible until the count is done.
- The properties load together with the structure when the tab opens (one
  extra small query); a failure shows the error in the Info view only.

**In the data tab**, the result bar also shows the estimate when the
navigator already has it: `20 row(s) · ≈ 1,204 in table`.

## Approach

One sensible way: extend the driver trait with
`table_properties(database, table)` and `count_rows(database, table)`, two
worker requests, and a new `StructureView::Info`. It follows how Columns,
Indexes and DDL already load and render. An alternative (show the properties
in the navigator, under the table node) was dropped: the navigator is a tree,
and a dozen properties per table would crowd it.

## Not doing

- No live refresh: the values are read when the Structure tab opens; close
  and reopen it for fresh numbers (Count exactly always counts anew).
- No table statistics beyond `information_schema.TABLES` (no `ANALYZE TABLE`,
  no partition details).

## My calls (check these)

- The **Count exactly** button: you confirmed the proposal without saying
  whether the estimate is enough; the button only costs time when you press it.
- Sizes in binary units (KiB/MiB/GiB), numbers with thousands separators.
