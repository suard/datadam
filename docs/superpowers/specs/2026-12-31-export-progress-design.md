# Progress of an export: calm, and still moving

**Why.** The text beside the spinner was jittery: it had the newest number of rows and tenths of a
second in every frame. Changing both once a second is calm, but it jumps.

**What.** `exporting all… 12.5 s, 1,234,567 so far`

- The time changes twice a second, in steps of half a second.
- At the same moments Datadam looks at how many rows are written. The number then counts evenly to
  that, until it looks again. So it is about half a second behind, and never more than what is written.
- The time is before the rows, so that it stays in its place while the number changes.
- Every digit has a box that fits any digit, because a 1 is narrower than an 8 in this font. So nothing
  moves until a number gets longer.
- Without animations the number changes twice a second, and does not count.

**Approaches.**

- Count evenly between two looks (chosen): smooth, and never wrong about what is written.
- Only look more often: less change, but it jumps more often.
- Guess ahead from the speed: not behind, but it can be too high and then has to go back.

**Not included.** The text of other work that loads, and the numbers of a finished result.
