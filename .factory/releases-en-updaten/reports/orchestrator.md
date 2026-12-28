# Closeout: releases, and updating from within Datadam

Factory: 1a7fd1d-dirty. GitHub mode: off. Everything is on local `main` (0347c87); **nothing was pushed**.

Datadam is now a macOS app that can update itself, and a tag can make a signed draft release. The spec is `../spec.md`,
as amended in `../decisions.md`.

| Unit | On main | Review | QA |
|---|---|---|---|
| U1 Rules, ports, settings | 82b3e58 | APPROVE, round 3 | `suite` |
| U2 App bundle, signing, workflow | 6d09506 | APPROVE, round 2 | PASS_WITH_FINDINGS, fixed in U3 |
| U3 Downloading and installing | 4978ec6 | APPROVE, round 3 | PASS, round 2 |
| U4 Menu, notice, restart, end-to-end | 0347c87 | APPROVE, round 4 | PASS_WITH_FINDINGS (5b9eadf), with M1 and M2 |

U4 had four review rounds because it was reviewed in two parts; no part needed more than two.

## Final checks

- On main, 0347c87: 580 tests pass, clippy (`-D warnings`) and fmt clean (orchestrator).
- End-to-end, 0.1.0 to 0.2.0 with the real app: passed for dev-1 on 0347c87's code, and for QA 3 of 3 on 5b9eadf.
- PostgreSQL 17 30/30, MariaDB 11 11/11, MySQL 8.4 11/11 (QA, 5b9eadf).

## Acceptance criteria

Nine of ten are met (table in `qa-u4.md`). **Partly:** the release workflow. Its steps ran locally, but it has never run on GitHub.

## Waiting for the human

1. **Five checks on the real Mac**, H1 to H5 in `qa-u4.md`: first open, Applications, restart, keychain, looks. Before the first
   release, because installed apps update with the code they have.
2. Done differently: a new private repo `suard/datadam` instead of a transfer (D49). Open: Tim's agreement on the licence, then making the repo public.
   Before that: a last scan of the history, with the three older screenshots.
3. The signing key and the GitHub settings: "Releasing" in the README.

## Follow-ups, not started

1. **Cmd+Q quits without asking and loses an open transaction** (seen by QA in the real app; it was there before this task). Advised as
   the next task, before the first public release. With it: QA U4 Q1 and Q2 (D46).
2. A `connections.json` that fails to read only once can still be replaced at the next save (D10).
3. The old copy can be removed after three rare events at once (D42).
4. One keychain item for all passwords would mean one question per update (spec 8).

## Decisions

48, all `autonomous` unless marked, in `../decisions.md`; the eight from before the spec are in `../alignment.md`. The ones a user notices:

| Question | Choice | Reverse |
|---|---|---|
| Self-signed certificate | No: tested, it does not avoid the keychain questions | Developer ID |
| One click on Update | Installs at once; the human restarts | Spec 5.3 |
| Any run during a restart | Datadam asks again before it quits | `agreed` in `app/updates.rs` |
| Looks of the notice | Accent colour, orange when it failed | Revert 5fa1128 |

## Left behind

- `target/tmp/update-end-to-end` in worktrees is removed with them. Containers `dd-reviewer-2-postgres`, `dd-reviewer-2-bouncer` and
  `dd-qa-postgres-gone` (all stopped) are from the previous task.
- The rendered images are in `../look/`, not committed.
