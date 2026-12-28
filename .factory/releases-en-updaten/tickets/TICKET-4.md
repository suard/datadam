# TICKET-4: Updating in the app: menu, notice, restart, README

status: done
assigned: dev-1
blocking: []
blocked-by: [1; 3 for the end-to-end part]
task: releases-en-updaten
qa: full
branch: factory/releases-en-updaten/u4

Spec: ../spec.md (sections named below are the contract), as amended in ../decisions.md

Scope: spec 9, the end-to-end test and the README parts of the spec.

- [x] Every strip state, button and Help menu entry of 9.2 has a simulator test, also when blocked.
- [x] Restart with an open transaction asks first; a failed install or relaunch keeps connections and transactions.
- [x] "Update automatically" is off by default, installs on quit or start, and never restarts by itself.
- [x] The end-to-end test passes: automatic from 0.1.0 to 0.2.0, and a damaged download leaves 0.1.0 working.
- [x] README: install and first open, updating, keychain question, making a release, key and backup, restoring the previous version.
- [x] Workspace tests, clippy and fmt are green.
