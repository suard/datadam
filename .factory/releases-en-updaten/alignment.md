# Alignment: releases and updating from within Datadam

Factory: 1a7fd1d-dirty. GitHub mode: off (local-only).

## Decided by the human (fixed; source: .factory/kickoff-2026-12-28.md)

Public repo under GitHub user `suard` after a transfer; macOS Apple Silicon first, open for Linux and Windows;
no paid Apple account for now; notice plus one-click update, human picks the restart; separate "update
automatically" setting, default off; tag -> Actions -> draft release that the human publishes.

## Autonomous answers (recommendations; the architect checks them against the repo)

| # | Question | Choice | Why |
|---|---|---|---|
| 1 | Where does the updater look? | GitHub's public "latest release" of one owner/name constant | Drafts are not listed there; one line to change if the name changes |
| 2 | How is an update trusted? | Ed25519 signature, public key built in, over data that includes version, platform and file hash | An old signed file cannot pass as a new version |
| 3 | No production key yet: what does the app do? | The build works; updating is unavailable and says why. The release workflow fails clearly without the key | The human makes the key; no placeholder key can ship by accident |
| 4 | Run as a plain binary (`cargo run`), from a read-only or translocated path? | No install; explain what to do (move the app to Applications) | macOS runs quarantined apps from a random read-only path |
| 5 | How is the app replaced? | Unpack and verify next to the current app, swap by rename, keep the old one until the new one is in place | A failure at any step leaves a working app |
| 6 | Where do the settings live? | Through a port, without any risk to the saved connections, also with an older config file | The config holds the human's connections |
| 7 | Where does the code go? | Rules in a core use case, a new port, adapter(s) in infra, wired in `main.rs` | ARCHITECTURE.md |
| 8 | Update check fails (offline, rate limit)? | Silent for the automatic check, a clear message for the manual one | No nagging |
