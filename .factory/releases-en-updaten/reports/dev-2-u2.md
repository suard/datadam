# U2: release build (dev-2)

- Factory: 1a7fd1d-dirty. Branch `factory/releases-en-updaten/u2`, not pushed.
- **Head: 2c49bf5fa6cc2a2c6ba4cd6cea1568865eebc3a1** (4 commits on the contract commit 6de743b)
- Checks (committed state): tests 429/429 · clippy `-D warnings` ✓ · fmt ✓ · release build ✓

## Built

| Part | Where |
|---|---|
| Envelope, public keys, platform, address of the releases | `crates/datadam-infra/src/envelope.rs`, `update-key.pub` (comment only) |
| `keygen`, `check`, `bundle`, `sign` | `crates/datadam-release` |
| Icon; `set_app_icon` does nothing in a bundle | `assets/logo/datadam.icns`, `crates/datadam/src/platform.rs` |
| Workflow | `.github/workflows/release.yml` |
| Notes, and the README sections on the icon and on releasing | `CHANGELOG.md`, `README.md` |

## Run locally

I took each script from `release.yml` itself and ran it with `bash -e`, with a throwaway key compiled in through
`DATADAM_UPDATE_PUBLIC_KEY`.

| Step | Result |
|---|---|
| Tag is on main (in a clone, with `origin/main` set to `main`) | `main`: exit 0; this branch: exit 1 with the message |
| `check` | `v0.1.0` passes; `v9.9.9` and a build without a public key each fail with a clear message |
| Test, Clippy, Build | exit 0 |
| `bundle` | zip of 8.8 MB, no `._` files, `codesign --verify --strict` passes before and after the zip, minimum macOS 13.0 |
| Build the release tool, `sign` | exit 0; the hash in the `.update` file equals `shasum` of the zip |
| The unpacked app | started with a temporary `HOME` and still ran after 4 s; stopped by process id |
| Private key in output, `dist` or commits | not found (the same search does find it in the key file) |

**Not run:** the workflow on GitHub, the three `uses:` actions, and `gh release create`. `actionlint` is not installed,
so the file was only parsed as YAML. I did not look at the icon, only at its file type and size.

## Decisions

1. **How `bundle` recognizes a test address.** The tool cannot see how another binary was compiled. So a program that
   calls `envelope::base_url()` with `DATADAM_UPDATE_URL` compiled in holds a fixed text, and `bundle` looks for it. It
   also refuses when the variable is set in its own environment or build. Checked in an optimized build: text present
   with the variable, absent without. **The app does not call `base_url()` yet**: until U3 does, only the variable
   checks work for the real app.
2. `base_url()` is in `envelope.rs`, next to the other compile-time override. The rule "plain `http` only on loopback"
   belongs to `GitHubReleases` and is left for U3.
3. `bundle` never replaces an existing `Datadam.app` or zip: `--out /Applications` would otherwise delete the user's app.
4. `bundle` refuses anything that is not an arm64 Mach-O program.
5. A line in `update-key.pub` that is not a key is skipped by the app. A test fails when a committed line is not a key.
6. `datadam-update.key` and `/dist` are in `.gitignore`.
7. The workflow uses the Rust version that is on the runner and does not update it.

## For the reviewer and QA

- A test build with only `DATADAM_UPDATE_PUBLIC_KEY` replaced is **not** refused by `bundle`; spec 4.1 names only the
  URL. `sign` compares with the keys compiled into the tool, so with that variable set it accepts the test key. The
  workflow sets neither. If the architect wants this refused too, it is a small change.
- `check` fails on the current source, as intended: there is no public key yet.
- QA: look at the icon in Finder and the Dock.

## Remains

- `CHANGELOG.md` 0.1.0 does not mention updating or the keychain question, because that is not in the app yet. U4 adds it.
- `ARCHITECTURE.md` (the new crate) is U1's.
- Human: confirm the repo name in `RELEASES_URL`, and do the "Once" steps under "Releasing" in the README.

---

# Delta after review round 1

- **New head: 005d7cb43be3973d03ede637c1c793091430b738** (2 commits on 2c49bf5), not pushed.
- Checks: tests 429/429 · clippy `-D warnings` ✓ · fmt ✓

| Point | Done |
|---|---|
| D14 | `bundle` also refuses a build with `DATADAM_UPDATE_PUBLIC_KEY`, unless `--test`. Test first (red, then green). Also tried with an optimized program that only reads the keys: with the variable refused, without it accepted |
| S1 | README: build the tool first, and give the key only to the finished program |
| S2 | README: run `check` before tagging, and commit `Cargo.lock` |
| N1 | The draft gets two files by their exact names |
| N2 | Comment in `sign.rs` narrowed |
| N4 | `tests/cli.rs` uses the `TempDir` of `src/testing.rs` |
| D19 | README: required reviewer on the environment, and a tag ruleset for `v*` |
| D20 | README: how to replace the key, and who is left behind |

**This replaces the first point under "For the reviewer and QA" above.** Following the workflow locally with a test key now
needs `--test` for `bundle`. After these changes I did not run the optimized build of the whole app again, and
`gh release create` is still not run; I only looked at its command.

## Merged with main

- **Head: 6d095060e9cba4710031ecaa76ebef0ca7f72bfd** (merge of `main` 82b3e58, no rebase), not pushed.
- Conflicts in `Cargo.lock`, `README.md` and `crates/datadam-infra/Cargo.toml`: both sides had only added lines; all are kept.
- Checks on the merged tree: tests 481/481 · clippy `-D warnings` ✓ · fmt ✓
