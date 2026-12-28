APPROVE

# Review round 2: U2 delta (reviewer-2)

- Factory: 1a7fd1d-dirty. Delta 2c49bf5..005d7cb43be3973d03ede637c1c793091430b738, in my own clone.
- Every agreed fix is in and works. No new findings. I would merge this.

| Point | Result | How checked |
|---|---|---|
| D14 test key | Fixed | An optimized program that only reads the keys, built with only `DATADAM_UPDATE_PUBLIC_KEY`: refused. Without the variable, or with `--test`: accepted |
| S1 key in compiling | Fixed | Followed the README with a logging `RUSTC_WRAPPER`: 0 rustc calls had the key |
| S2 `Cargo.lock` | Fixed | Version to 0.2.0, then the README's `check`: names the missing notes, then passes, and updates `Cargo.lock`. The `--locked` build after it works |
| N1 files in the draft | Fixed | Ran the real step with a stand-in for `gh` and extra files in `dist`: only the two named files are passed, and both exist |
| N2, N4 | Fixed | Comment is now correct; one shared `TempDir` |
| D18 (N3) | Accepted, nothing to change | |
| D19, D20 | In the README as decided | Read; the order for replacing the key is right |

**README steps, followed literally with a throwaway key:** keygen, public key committed, version and notes, `check`, commit,
optimized build of the app, `bundle`, `sign`. All pass: a zip of 8.8 MB, `codesign --verify --strict` passes, minimum
macOS 13.0, and no untracked files are left in the repo.

**Checks:** tests and clippy (`-D warnings`) of `datadam-infra` and `datadam-release` pass, fmt is clean. **Not run:** tests of the
other crates (unchanged in the delta; QA runs the full suite), the GitHub settings, merging and tagging, the workflow on
GitHub and the real `gh release create`, and starting the app.

**Still true until U3:** the app does not call `public_keys()` or `base_url()` yet, so the mark is not in the app itself. The
U3 round should check that `bundle` refuses a real app built with either variable.

---

# Round 1 (verdict then: CHANGES_REQUESTED)

# Review round 1: U2 (reviewer-2)

- Factory: 1a7fd1d-dirty. Baseline 6de743b, head 2c49bf5fa6cc2a2c6ba4cd6cea1568865eebc3a1, reviewed in my own clone.
- No blockers, 2 should-fix (both in the README), 4 nits, 2 points for the architect. D14 is left out, as asked.
- The code and the workflow are sound: I found no way around the signature check, no script injection, and no key in
  output or commits. With S1 and S2 fixed I would merge it.

## Should-fix

**S1. The README's manual signing command shows the private key to third-party build code.** `README.md:202`
- Input: `DATADAM_UPDATE_KEY=$(cat …) cargo run -p datadam-release -- sign --dist dist`, when the tool still has to be
  compiled (fresh checkout, changed source, new Rust version).
- What happens: cargo passes its environment to everything it starts. I logged this with a `RUSTC_WRAPPER` and a
  throwaway key: 60 rustc calls had the key in their environment. Proc macros run inside those calls. Build scripts
  inherit the same environment (not logged separately). When the tool was already built, the count was 0, so
  following the three commands in order normally does not expose it.
- Should be: as in `release.yml`, build first and give the key only to the finished program:
  `cargo build --locked -p datadam-release`, then `DATADAM_UPDATE_KEY=$(cat …) ./target/debug/datadam-release sign --dist dist`.

**S2. Following "For each release" literally gives a tag that cannot be released.** `README.md:189`
- Input: set `version = "0.2.0"` in `Cargo.toml`, add the notes, merge, tag. The steps do not mention `Cargo.lock`.
- What happens: the first cargo step in CI stops with `cannot update the lock file … because --locked was passed`
  (reproduced, exit 101). The tag is already pushed by then and has to be removed or moved.
- Should be: step 1 also says to run `cargo run -p datadam-release -- check --tag v<version>` and commit `Cargo.lock`.
  That updates the lock file and checks tag, notes and key before anything is pushed.

## Nits (do not block)

- **N1** `release.yml:83`: `dist/*.zip dist/*.update` publishes every matching file in the artifact. If a dependency's
  build script in the build job adds `dist/Other.zip`, it lands unsigned in the draft. Naming the two files exactly
  prevents that.
- **N2** `sign.rs:42`: the comment "a release that it refuses never leaves here" promises too much. A text file named
  `Datadam-0.1.0-macos-arm64.zip` is signed with exit 0 (reproduced); the app would refuse it when staging. Spec 4.1 asks
  only for the envelope check, and in CI the zip comes from `bundle`, so either narrow the comment or unpack and run
  `codesign --verify` first.
- **N3** `bundle.rs:20`: the version in `Info.plist` is the tool's, and nothing compares it with the binary. By reading:
  bundling an old `target/release/datadam` after a version change gives a "0.2.0" that calls itself 0.1.0 and keeps
  offering 0.2.0. CI and the README both build first, so this needs a skipped step.
- **N4** `testing.rs:7` and `tests/cli.rs:10`: the same `TempDir` twice (Duplicated Code).

## For the architect (the diff follows the spec here)

- **A1. Whoever can push a `v*` tag can get the key.** GitHub runs the workflow file from the tagged commit, so a tag on
  a commit with a changed `release.yml` skips "The tag is on main" and can print the key. An environment limited to tags
  `v*` does not stop that. Proposal for spec 4.2 and the README: a required reviewer on the environment `release`, and a
  tag ruleset for `v*`. This matters as soon as anyone but the owner can push. From knowledge of GitHub, not tested.
- **A2. Replacing the key strands people who skip a version.** The app only looks at the latest release. Whoever never
  installed the version that lists both keys refuses everything after it. Also, `sign` compares with the *current* key
  file, so replacing the key in one step passes every check while all installed apps refuse it. The README should say
  how long to keep signing with the old key, and that the skipped users must download by hand.

## Spec conformance

| Point | Result |
|---|---|
| 3.2 envelope | As specified: size, newline, prefix, signature, only then the payload. Any listed key counts; no keys means refused. OpenSSL verifies a signed file independently, over exactly the bytes in the spec |
| 3.3 bundle | All plist keys, whole bundle signed last, verified before and after the zip, no `._` files. The icon renders correctly |
| 3.4 notes | Exact version, empty, missing and over 8,000 characters are covered |
| 4.1 commands | All four. A real optimized program with a test URL is refused, the same program without it is accepted |
| 4.2 key | Mode 0600, never overwritten, errors do not repeat it, only a comment in the committed file |
| 4.3 workflow | Permissions, environment, key and token scope, and tag through `env:` are as specified. The three pinned commits are exactly the named version tags (looked up with `git ls-remote`) |
| Accepted by the spec | The release job compiles the tool's own dependencies (including keyring, through `datadam-infra`) before the key is used. These are far fewer than the app's, but not zero |

Standards: commit messages follow the style of `git log`, as `dev-rules.md` asks, and dependencies point the right way.
`ARCHITECTURE.md` is U1's and already names the crate there.

## Checks

| Check | Result |
|---|---|
| `cargo test` for `datadam-infra`, `datadam-release`, `datadam` | exit 0 |
| `cargo clippy --all-targets -- -D warnings`, same crates | exit 0 |
| `cargo fmt --all --check` | clean |
| Tests of `datadam-infra` and `datadam-release` with version 0.2.0 | pass |
| `check` with tag `v0.1.0;id` | refused with a clear message |

**Not run:** tests of core, MySQL and PostgreSQL (unchanged; QA runs the full suite), the optimized build of the whole app (I
bundled the debug build), starting the app, the workflow on GitHub, and `actionlint` (not installed; the file parses as YAML).

**Merge danger:** low for the code, since nothing ships until a key is committed and a tag pushed. The first public release is
a one-way door: `RELEASES_URL` and the public key are then fixed in installed apps.
