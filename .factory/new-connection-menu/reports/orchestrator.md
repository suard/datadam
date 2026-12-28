# Closeout: a submenu for new connections, with an icon per database type

Factory: 1a7fd1d-dirty. One unit, on main as 86c162c. Review: APPROVE in round 3. QA: `suite`, by the reviewer.

- Main, 86c162c: 605 tests and `quit_hook` pass, clippy (`-D warnings`) and fmt clean (orchestrator). Linux container: 567 pass (reviewer).
- The human approved the look from pictures. After that the mark for read only or cautious moved before the name (D3); the human was told.
- **Not tried in the real app**, by anyone.

## Follow-ups, not started

1. Deleting a connection drops its open transaction without asking (QA Q1 of `cmd-q-en-ci`).
2. The official logos, if the owners give permission (D1).

The pictures are in `../look/`, not committed.
