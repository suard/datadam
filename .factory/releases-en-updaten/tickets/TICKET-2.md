# TICKET-2: Release build: app bundle, signed update file, workflow

status: done
assigned: dev-2
blocking: [3]
blocked-by: [1 (contract commit)]
task: releases-en-updaten
qa: full
branch: factory/releases-en-updaten/u2

Spec: ../spec.md (sections named below are the contract), as amended in ../decisions.md

Scope: spec 3 and 4, `envelope.rs`, and the U2 tests of spec 11.

- [x] `datadam-release` has `keygen`, `check`, `bundle` and `sign` as in 4.1; wrong input fails with a clear message.
- [x] `bundle` gives a `Datadam.app` with icon and version that passes `codesign --verify --strict` before and after the zip, without `._` files.
- [x] The envelope verifies before parsing; one changed byte in signature, prefix or data is refused.
- [x] No private key is printed or committed; `sign` refuses a key that does not match the committed public key.
- [x] `release.yml` follows 4.3: two jobs, least permissions, pinned actions, draft only. Every step except the `gh` ones is run locally.
- [x] `CHANGELOG.md` exists. Workspace tests, clippy and fmt are green.
