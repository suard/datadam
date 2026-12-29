# Closeout: ask before deleting a connection, and version 0.2.1

One unit, on main as 97c283d. Review: APPROVE in round 1. QA: PASS_WITH_FINDINGS in the real app, on PostgreSQL 17 and MariaDB 11.
Version 0.2.1 is ready on `main`; there is no tag and no release. The new connection menu now has been tried in the real app too.

## Follow-ups, not started

1. **Saving an edited connection drops its open transaction without a question** (reviewer P1). The same kind of loss.
2. A tooltip covers the first line of an open menu (QA 1), from the new connection menu.
3. The orange warning has too little contrast (QA 2).
4. The question can say "0 transactions are still open" (N1), a very long name runs out of it (N2), and Tab does not reach its buttons (QA 3).
5. "Disconnected: #1" after a delete. A connection deleted while connecting stays open until Datadam quits.
6. N1 of `check-every-start`.

Before the release: the end-to-end update test, which takes the foreground (`check-every-start/reports/orchestrator.md`).
