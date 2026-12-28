PASS_WITH_FINDINGS

# QA of U2: release build (round 1)

- Factory: 1a7fd1d-dirty. My own clone, throwaway keys only, macOS 26 on arm64.
- **005d7cb43be3973d03ede637c1c793091430b738**: release path and wrong inputs.
- **6d095060e9cba4710031ecaa76ebef0ca7f72bfd** (merged with main 82b3e58): full suite, release path again, test builds, workflow scripts.
- Three low findings; none blocks landing. No human-eyes items are open for U2.
- My own merge of 005d7cb with 82b3e58 conflicted in `Cargo.lock`, `README.md` and `crates/datadam-infra/Cargo.toml`.
  dev-2's resolution keeps the lines of both sides and changes nothing else (checked with `git show --remerge-diff`).

## Findings (all low)

| # | Where | Input | What happens | Should be |
|---|---|---|---|---|
| Q1 | `bundle.rs:64`, the `codesign` calls | `bundle` with the first 5 MB of a real binary, then again with the good binary | The first call fails correctly, but leaves an unsigned `Datadam.app` in `--out`. The second call stops with "already exists; remove it first" | Remove the app it made itself when a later step fails |
| Q2 | `bundle.rs:16` and `:29`, `ARM64_PROGRAM` | `bundle --binary` with an arm64 `.dylib` | Exit 0, and a signed "Datadam.app" that cannot start. Only the magic number and processor are checked | Also check that the file type is a program (`MH_EXECUTE`, bytes 12-15). Needs a wrong path, so CI cannot hit it |
| Q3 | `README.md:214`, "To make the files by hand" | Follow the commands for a second release with the previous `dist` still there | By the same check as in Q1, `bundle` stops on the old `Datadam.app`. The message is clear, the README does not mention it | One line: start with an empty `dist` |

## Full suite on 6d09506

| Check | Result |
|---|---|
| `cargo test --workspace --locked` | 481 passed, 0 failed |
| Integration: PostgreSQL 17 / MariaDB 11 / MySQL 8.4, own containers | 30 / 11 / 11 passed |
| clippy `--workspace --all-targets -D warnings`, `cargo fmt --all --check` | clean |

## Release path as in the README (both SHAs, same results)

| Step | Result |
|---|---|
| `check` before there is a key | refused: no public key |
| `keygen`, public key in `update-key.pub`, `check` | pass; key file has mode 0600 |
| Optimized build, `bundle`, `sign` | exit 0; zip of 8.8 MB |
| Bundle | all plist keys of spec 3.3, minimum macOS 13.0 in the plist and the program, arm64 only, resources sealed |
| Zip | no `._` files; unpacked with `ditto` and with `unzip` it is identical to the original, and `codesign --verify --strict` passes |
| `.update` file | OpenSSL verifies the signature over exactly the bytes of spec 3.2, and refuses it after changing the version. Hash, size and notes are right |
| Start the unpacked app with a temporary `HOME` | still running after 6 s, nothing in its log; stopped by process id. The real config and `~/Library` did not change |
| As macOS sees it | name Datadam, `dev.datadam.datadam`, version 0.1.0. I looked at the icon that macOS gives for the file and for the running app (on 005d7cb): the Datadam icon, sharp |
| Private key | not in output, `dist` or the clone; the same search does find it in the key file |

I put the public key in the file without committing it.

## Wrong inputs (005d7cb)

Each fails with exit 1 and a clear message, unless noted:

- **check:** tag without `v`, other version, `v0.1.0;id`, trailing newline, no tag; notes missing, empty or 8,001 characters; no changelog.
- **keygen:** key exists (not overwritten), read-only folder, `--out` is a file.
- **sign:** no key, blank, not base64, cut off, a key that is not in the file, no zip, empty zip, notes missing. No message repeats the key, and nothing is
  written after a refusal. Accepted, as they should be: a key with a Windows line ending, and notes of 8,000 emoji or control characters.
- **bundle:** missing file, text, folder, Intel, universal, cut off (Q1), existing output, read-only folder. A path with spaces works. Dylib: Q2.
- **Test builds (6d09506):** an optimized program built with only `DATADAM_UPDATE_PUBLIC_KEY`, or only `DATADAM_UPDATE_URL`, is
  refused; accepted with `--test`, and without the variables. Setting either variable while running `bundle` is refused too.

## Workflow (6d09506)

Permissions, environment, runner, pins, and where the key and token are available match spec 4.3; no `${{ }}` inside a script. The
"tag is on main" script gives exit 1 off main and 0 on main. The draft step, with a stand-in for `gh`, passes the two exact files.

## Not checked

- The workflow on GitHub, the three actions, the real `gh release create`, the GitHub settings; `actionlint` is not installed.
- The keychain round trip (safety rules), and a downloaded app under Gatekeeper (spec 11, for the human).
- I did not take a picture of the window or use the app by hand; U2 changes nothing there.
- The app does not read the keys or address yet, so `bundle` cannot recognize a real test build of the **app** until U3. Check that in U3's round.
