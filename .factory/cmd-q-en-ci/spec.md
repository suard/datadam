# Spec: quit safely with Cmd+Q, and test every push

Author: orchestrator, `autonomous`. Factory: 1a7fd1d-dirty. GitHub mode: off (local gates; the orchestrator pushes `main`).
Lane: fast. Two independent units, no new subsystem, green suite. Reviewer for both, QA for U1 because it can lose data.

## U1. Quitting on macOS goes through the app

Seen in the real app (qa-u4.md of `releases-en-updaten`): `terminate:` ends the process without `App::update`. An open
transaction is lost without a question, and a waiting update is not installed.

Required, for each way in: Cmd+Q, Datadam > Quit in the menu bar, Quit in the Dock menu, and logging out or shutting down.
- It takes the same path as the close button: ask when a transaction is open; Cancel keeps the app and the transaction.
- Without an open transaction the app quits at once, and a staged update is installed first.
- Logging out or shutting down: the app may hold it up only while it asks. Cancel cancels the logout; after agreeing it continues.
- Quitting twice, or while a question is already open, does not stack questions, hang or skip the question.
- Nothing changes on Linux and Windows.

Design: the platform part stays in `platform.rs` behind a small interface that only turns "macOS wants to quit" into a message; the
decision stays in `App::update` (invariant 5). The likely hook is `applicationShouldTerminate:` on the app's delegate, because all four
ways pass there; swapping only the menu item's action would miss the Dock and logging out. The delegate belongs to winit: prove in a small
prototype outside the repo that the hook works with our winit version before building on it, and say what happens after an upgrade of winit.
If it cannot work, stop and report the alternatives.

Also: README sentence that the end-to-end test takes the foreground, so do not type meanwhile (QA U4 Q1). Q2's text becomes true; check it.

## U2. `.github/workflows/ci.yml`

- On every push to any branch, and on pull requests from forks only, so nothing runs twice. `permissions: contents: read`, no secrets.
- One Linux job (cheapest runner; the repo is private now): `cargo fmt --all --check`, clippy `--workspace --all-targets --locked -- -D warnings`,
  `cargo test --workspace --locked`. A newer push to the same branch cancels the older run, except on `main`. A time limit of 30 minutes.
- Actions pinned by commit as in `release.yml`; cache with `actions/cache` or none; no other third-party actions.
- It must be green on Linux for real: run the same commands in a Linux container. Nobody has built Datadam there lately. Fix what does not
  build or fails, without weakening a test or silencing a warning that is right. Say which tests are skipped on Linux.
- README: one short line on what runs where. The macOS tests run at each release.

## Design sanity pass

One new seam (macOS quit to message), small, testable without macOS through the message. U2 touches no app behaviour. No architect needed:
the only open question is technical and is settled by the prototype.
