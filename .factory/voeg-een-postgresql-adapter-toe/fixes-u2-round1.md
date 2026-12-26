# U2, fixes after gate round 1

Branch factory/voeg-een-postgresql-adapter-toe/u2 (now aaf2b45). Reports: reports/reviewer-u2.md, reports/qa-u2.md. Reasons: the last lines of decisions.md. Test first for each.

1. reviewer B1 = qa F1: `U&"…"` followed by `(` or by `UESCAPE` is a write. Add the inputs from both reports.
2. reviewer S1 = qa F5: a `U&"…"` among the EXPLAIN options counts as ANALYZE.
3. qa F2: make the three cases able to fail; check with the mutations QA describes.
4. qa F4: `REINDEX (CONCURRENTLY false)` is not `Standalone`; `PREPARE transaction AS …` is not `Commit`.
5. Decision D2: `SET [LOCAL] TRANSACTION …` begins a transaction in manual commit; the other settings do not.
6. Decision D1: the extra function names.

Not now: reviewer N1 and N2, qa F3. Full checks, commit, delta notes with the new head in reports/dev-2-u2.md.
