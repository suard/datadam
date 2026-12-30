# Sort icon in the result grid header

Status: approved 2026-12-30.

## Why

The sort arrow sits right after the column name and unsorted columns show nothing, so you cannot
see that a header is clickable, and a long name can push the arrow out of view.

## Design

- Every column header has an icon at its right edge. A long name is cut off before the icon.
- Not sorted (natural order): small up and down triangles in a muted colour, like PhpStorm.
- Sorted: only the active triangle, in the accent colour, in the same place, so nothing shifts.
- Data viewer and SQL results look the same. The row number column has no icon.

Not changing: the click order (ascending, descending, off), the tooltip, and how rows are sorted.

## Approaches

- **Canvas triangles (chosen):** same technique as the navigator's expand arrow; exact alignment.
- Text such as `⇅`: depends on the font and is hard to align.
- SVG: adds image support for a single icon.

## Left to the builder

Exact triangle size, spacing and muted shade, checked in a screenshot in the light and dark theme.
