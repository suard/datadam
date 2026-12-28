# TICKET-3: Adapters: fetch releases and install on macOS

status: done
assigned: dev-2
blocking: [4 (end-to-end part)]
blocked-by: [1, 2]
task: releases-en-updaten
qa: full
branch: factory/releases-en-updaten/u3

Spec: ../spec.md (sections named below are the contract), as amended in ../decisions.md

Scope: spec 6 and the U3 tests of spec 11.

- [x] `GitHubReleases` and `MacInstaller` implement the ports; other platforms are `Blocked::Platform`.
- [x] Every failure listed under U3 in spec 11 is tested against a local server and temporary bundles; the current bundle is byte for byte the same afterwards.
- [x] HTTPS only, also on redirects; plain http only for a loopback compile-time override. No runtime override of key or URL.
- [x] The swap is atomic; a second Datadam gets `Busy`; leftovers are cleaned up.
- [x] `ureq` is used without aws-lc. Workspace tests, clippy and fmt are green.
