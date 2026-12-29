# Ask before deleting a connection with an open transaction, and prepare 0.2.1

Author: orchestrator. Approved by the human on 2026-12-29. Size: small, one unit.

## Why

QA saw it in the real app (`cmd-q-en-ci/reports/qa-u1.md`, Q1): right-click a connection > Delete throws away its open transaction at once.
Disconnect, a few lines below it in `app/actions.rs`, does ask.

## What

1. Delete on a connection with an open transaction, in one or more of its tabs, asks first, in the same way and with the same rules as
   Disconnect. The question says that the connection is deleted and what is lost.
2. Cancel or Escape changes nothing: the connection, its tabs, its saved password and the transaction stay, and Commit still works.
3. Agreeing does what Delete does now: roll back, close, remove the connection and its password. A transaction that began after the question
   was asked is not lost without a new question, if Disconnect has that rule too.
4. Without an open transaction Delete works as it does now, without a question.
5. The question to quit stays on top, as for the other questions.
6. **Version 0.2.1**, in a commit of its own: `Cargo.toml`, `Cargo.lock` (only our crates) and a CHANGELOG section with what users notice since
   v0.2.0: this question, and that Datadam now looks for a new version at every start and daily while it stays open.
   `cargo run --locked -p datadam-release -- check --tag v0.2.1` says it is ready.

## Not in this task

A question for every Delete, a tag, a release, and N1 of `check-every-start`.
