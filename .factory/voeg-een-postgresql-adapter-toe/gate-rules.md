# Rules for every gate round on this task (reviewers and QA)

- Local mode: no GitHub, never push, no commits. Verify exactly the pinned SHA, in your own clone or worktree outside the developer's worktree, and remove it afterwards.
- Contract: /Users/suard/Code/datadam/.factory/voeg-een-postgresql-adapter-toe/spec.md as amended by /Users/suard/Code/datadam/.factory/voeg-een-postgresql-adapter-toe/decisions.md. What is decided there is not a finding; if you think a decision is wrong, say so separately with evidence.
- Keep slow checks quick without skipping any: run independent ones at the same time in one call, each with its own target directory.
- Docker: leave containers you did not start alone. Your own: name dd-<your role>-<server>, image postgres:17-alpine for PostgreSQL, bound to 127.0.0.1 on a free port; remove only those. Do not remove images.
- Every finding: file and line, a concrete input, what happens, what should happen.
- Verdict on the first lines of the report. Reviewers: APPROVE or CHANGES_REQUESTED. QA: PASS, PASS_WITH_FINDINGS or FAIL.
- Keep cleaning up apart from other work: one plain command per container (`docker rm -f <literal name>`), and literal paths inside your own scratchpad for files. Never in the same command as a check or a report. If a command is refused, do not send it again in another form: leave the leftovers and list them in your report.
