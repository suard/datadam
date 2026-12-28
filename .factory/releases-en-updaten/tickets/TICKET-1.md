# TICKET-1: Update rules, ports and settings in core

status: done
assigned: dev-1
blocking: [2, 3, 4]
blocked-by: []
task: releases-en-updaten
qa: suite
branch: factory/releases-en-updaten/u1

Spec: ../spec.md (sections named below are the contract), as amended in ../decisions.md

Scope: spec 5 and 7, and the U1 row of spec 10.

- [x] First commit holds only the contracts (spec 10): types, `UpdateError`, port traits, `Ports`, fakes, blocked placeholders in `main.rs`. Existing tests pass unchanged.
- [x] Every row of the table in 5.3 has a test; "not newer" is refused in `checked`, `prepare` and `at_start`.
- [x] A failure at each `prepare` step cleans up; a broken staged update is not retried at every start.
- [x] Settings have their own file; missing and unknown fields work; `connections.json` keeps its format.
- [x] An unreadable `connections.json` survives a save byte for byte; if it cannot be set aside, the save fails.
- [x] `ARCHITECTURE.md` is updated. Workspace tests, clippy and fmt are green.
