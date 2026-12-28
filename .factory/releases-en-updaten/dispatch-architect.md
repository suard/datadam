# Dispatch: architect, spec for releases and updating

Project: /Users/suard/Code/datadam. Factory: 1a7fd1d-dirty. GitHub mode: off.
Task and acceptance criteria: /Users/suard/Code/datadam/.factory/task.md.

Read first: /Users/suard/Code/datadam/.factory/releases-en-updaten/alignment.md, /Users/suard/Code/datadam/.factory/releases-en-updaten/safety.md (binding), ARCHITECTURE.md, crates/datadam-core/src/ports.rs,
crates/datadam-infra/src/config_file.rs, crates/datadam/src/{main,platform,worker}.rs and crates/datadam/src/app/.

Your mandate is validation, not transcription: challenge the autonomous answers against the repo and against real
macOS behaviour, then write /Users/suard/Code/datadam/.factory/releases-en-updaten/spec.md (header names you as author). The human's decisions are fixed; if one cannot
work, say so instead of changing it. Record each amendment with its reason.

The spec must settle:
1. Release format: bundle layout, Info.plist, icon, archive type, file names, signed manifest, how notes get in.
2. The workflow: triggers, runner, version check, least permissions, pinned actions, secrets, draft release. The build,
   pack and sign steps are scripts or tools that also run locally, so all but the GitHub part is testable now.
3. The signing key: format and tool, how the human makes and backs it up, how the public key gets into the build.
4. Core rules and state machine: when to check, what counts as newer, notice, download, verify, ready, install, failed;
   manual, one-click and automatic mode; ports with their exact signatures.
5. Installing and restarting on macOS: replacing a running .app, translocation, quarantine, no write access, disk full,
   a crash halfway, two running instances, the existing open-transaction prompt, relaunching.
6. Settings storage: old and new config files, and no way to lose saved connections.
7. The self-signed certificate question: prototype it outside the repo in a temporary keychain if safety.md allows.
   Report what you observed, separate from what you expect. Otherwise give the human exact steps.
8. UI: notice, menu item, settings, progress, errors, version display; English texts like the rest of the app.
9. Dependencies: HTTP client, archive, signature; small, and fitting the existing rustls/ring choice.
10. Decomposition: 2 to 4 units, each a behaviour seam, contracts pinned so two developers can work in parallel.
11. Test strategy, with an end-to-end proof from an old to a new version against a local server.

No production code and no commits from you. End with /Users/suard/Code/datadam/.factory/releases-en-updaten/reports/architect.md: decided, amended, what remains.
