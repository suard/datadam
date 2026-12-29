# TICKET-1: Ask before deleting a connection with an open transaction, and 0.2.1

status: done
assigned: dev-1
blocking: []
blocked-by: []
task: delete-asks
qa: full
branch: factory/delete-asks/u1

Spec: ../spec.md. Every numbered requirement there is an acceptance criterion.

- [x] All requirements are met, each with a test. (`97c283d`; table in reports/dev-1-u1.md; 6 is checked with the release tool)
- [x] Workspace tests, clippy and fmt are green. (`97c283d`: 632 passed + `quit_hook`)
