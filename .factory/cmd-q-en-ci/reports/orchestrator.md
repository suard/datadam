# Closeout: quit safely on macOS, and test every push

Factory: 1a7fd1d-dirty. GitHub mode: off; the orchestrator pushes `main` to `suard/datadam`, as the human approved.

| Unit | On main | Review | QA |
|---|---|---|---|
| U1 Quitting on macOS goes through the app | 15b176d | APPROVE, rounds 1 and 2 | PASS_WITH_FINDINGS, none blocks |
| U2 Test every push on Linux | 5038d2d | APPROVE, round 1, nit fixed | `suite`, by the reviewer |

## Final checks

- 15b176d, tests, clippy (`-D warnings`) and fmt: 591 passed and `quit_hook` ok, both clean (orchestrator, on main)
- First CI run on GitHub (5038d2d): green, 544 tests, 4.5 minutes.
- Real app, by QA: five ways to quit, on PostgreSQL 17 and MariaDB 11: always asked, Cancel kept the lock, agreeing rolled back.

## Waiting for the human

Four checks that only a person can do, in `qa-u1.md` under "For the human": a real logout, the real Dock, a real key press, the real
save dialog of an export. Use a test database.

## Follow-ups, not started

1. **Deleting a connection drops its open transaction without asking** (QA Q1). Advised as the next task: the same kind of loss.
2. A click in a password field right after typing can crash the app (QA Q2, a bug in iced 0.14). Rare; needs a report or a newer iced.
3. Show "Quitting…" while the app cleans up (QA Q3, reviewer N3).
4. A logout can cut off an install or an export that is being written (reviewer N2).
5. After a winit upgrade the quit hook can stop working. Only the test `quit_hook` on a Mac shows that, not CI.

## Left behind

- Image `ubuntu:24.04` in Docker, pulled by dev-2. Three crash reports `datadam-2026-12-28-181*.ips` in `~/Library/Logs/DiagnosticReports`.
