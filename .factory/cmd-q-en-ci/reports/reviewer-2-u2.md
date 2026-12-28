APPROVE

# Review: U2 of cmd-q-en-ci, test every push (reviewer-2)

- Factory: 1a7fd1d-dirty. Base 43b4aea, head 5de33fc11b5b0ce0c146f85d0f9761f1b4c92bc0, in my own clone.
- No blockers, no should-fix, 1 nit. I would merge this.
- **I did not repeat the Linux run.** `docker version` gave only the client part and then hung; I stopped it after 10 seconds and did
  not restart Docker. That it is green on Linux rests on dev-2's run in a container, and on the first push.

## Nit (does not block)

- **N1** `README.md:199-200`: "the tests that need macOS run there at each release" is not true for two of the 36.
  `datadam_updates_itself` and `relaunching_starts_the_app_with_the_same_home` return at once without `DATADAM_TEST_UPDATE`, and
  neither workflow sets it. They count as passed but test nothing. Someone could think that updating is tested end to end at each
  release. Suggestion: add "except the end-to-end update test, which you run by hand (see below)". The rest of the
  sentence is true.

## What was asked in particular

| Subject | Result |
|---|---|
| Triggers | Right. `branches: ["**"]` also matches names with slashes, and without `tags` a tag push does not start it, so it does not run beside `release.yml` |
| Fork condition | Right. A push always runs. A pull request runs only if its head repo is another one, also when that fork has been deleted. One from this repo shows a skipped run, as dev-2 reports |
| Concurrency on branches | Right. The group is the ref, so a newer push cancels the older run. A fork's pull request has `refs/pull/<n>/merge`, so it cannot cancel a branch, also when the fork's branch is called `main` |
| Concurrency on `main` | Right, and needed. Each run has its own group. With only `cancel-in-progress: false`, GitHub would still drop a run that is waiting |
| Permissions | `contents: read`, no secrets, `persist-credentials: false`. It uses `pull_request`, not `pull_request_target`, so code from a fork gets no more than that |
| Action pin | Right. `git ls-remote` gives 3d3c42e5aac5ba805825da76410c181273ba90b1 for `v7.0.1`. It is the same pin as in `release.yml` |
| Runner label | `ubuntu-24.04-arm` exists for private repos: 2 CPUs, 8 GB memory, 14 GB disk. $0.005 a minute, against $0.006 for x64. `ubuntu-slim` is $0.002 but stops after 15 minutes, so the choice fits the limit of 30 |
| Commands | Exactly the three from the spec, with `--locked`. No cache and no other actions |

The facts about GitHub come from its documentation, read today; nothing was run there.

## Checks on the pinned commit (macOS)

| Check | Result |
|---|---|
| `cargo test --workspace --locked` | 580 passed, 0 failed |
| `cargo clippy --workspace --all-targets --locked -- -D warnings` | exit 0 |
| `cargo fmt --all --check` | clean |
| `ci.yml` | parses as YAML; `actionlint` is not installed |

**Not checked:** the workflow on GitHub (watch the first push), and the tests that need a database server or the keychain.
They are skipped without their variables, in CI too.

**Merge danger:** low. It touches no app code and can be undone with one commit. The runner follows stable Rust, so a new
version can turn CI red without a change here; `release.yml` has the same.
