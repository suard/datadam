# Rules for every gate round on this task (reviewers and QA)

- Local mode: no GitHub, never push, no commits. Verify exactly the pinned SHA, in your own clone or worktree outside the developer's worktree, and remove it afterwards.
- Contract: /Users/suard/Code/datadam/.factory/releases-en-updaten/spec.md as amended by /Users/suard/Code/datadam/.factory/releases-en-updaten/decisions.md. What is decided there is not a finding; if you think a decision is wrong, say so separately with evidence.
- Keep slow checks quick without skipping any: run independent ones at the same time in one call, each with its own target directory.
- Docker: leave containers you did not start alone. Your own: name dd-<your role>-<server>, image postgres:17-alpine for PostgreSQL, bound to 127.0.0.1 on a free port; remove only those. Do not remove images.
- Every finding: file and line, a concrete input, what happens, what should happen.
- Verdict on the first lines of the report. Reviewers: APPROVE or CHANGES_REQUESTED. QA: PASS, PASS_WITH_FINDINGS or FAIL.
- Keep cleaning up apart from other work: one plain command per container (`docker rm -f <literal name>`), and literal paths inside your own scratchpad for files. Never in the same command as a check or a report. If a command is refused, do not send it again in another form: leave the leftovers and list them in your report.

- Also binding: /Users/suard/Code/datadam/.factory/releases-en-updaten/safety.md
- **Disk space is short.** Before a build run `df -h /Users/suard`; under 4 GB free: stop and report. Build with `CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0`. Use one target directory per role, plus one for clippy, and remove your own when your round is done. Do not delete `target/` in the main checkout or anyone else's files.
- `cargo fmt --all --check` must be clean too.
