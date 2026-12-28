# Rules for every developer on this task

- The spec is /Users/suard/Code/datadam/.factory/releases-en-updaten/spec.md. It is the contract: if it is wrong or unclear, stop and say so in your report instead of deviating.
- Work only in your ticket's worktree and branch. `.factory/` is not in the worktree: use the absolute paths here, and never add it to your commits.
- **Never push**, no PRs (.factory/rules.md). Commit on your branch, small and in the style of `git log`.
- TDD. Before you report: `cargo test --workspace` and `cargo clippy --workspace --all-targets`, both green, on the committed state.
- Keep slow checks quick without skipping any: run independent ones at the same time in one call. Cargo locks a target directory, so give clippy its own CARGO_TARGET_DIR inside your worktree's target/.
- Docker: leave containers you did not start alone. Your own: name dd-<your role>-<server>, bound to 127.0.0.1 on a free port; remove only those when you finish.
- Set the ticket's status, tick acceptance boxes you have evidence for, and write /Users/suard/Code/datadam/.factory/releases-en-updaten/reports/<your role>-u<n>.md: head commit SHA, what was done, decisions, check output, what remains.
- Keep cleaning up apart from other work: one plain command per container (`docker rm -f <literal name>`), and literal paths inside your own scratchpad for files. Never in the same command as a check or a report. If a command is refused, do not send it again in another form: leave the leftovers and list them in your report.

- Also binding: /Users/suard/Code/datadam/.factory/releases-en-updaten/safety.md
- **Disk space is short.** Before a build run `df -h /Users/suard`; under 4 GB free: stop and report. Build with `CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0`. Use one target directory per role, plus one for clippy, and remove your own when your round is done. Do not delete `target/` in the main checkout or anyone else's files.
- `cargo fmt --all --check` must be clean too.
