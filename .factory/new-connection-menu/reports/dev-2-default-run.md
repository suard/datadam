# dev-2: a plain `cargo run` starts the app

SHA: `f28ab21400173090284c9773909c323d13673bcc` on `factory/default-run` (one commit on d2a1ec3). Not pushed.

## Done

`default-members = ["crates/datadam"]` in the root `Cargo.toml`, with a comment of two lines. Nothing else changed.

## Proof

Run with `CARGO_TARGET_AARCH64_APPLE_DARWIN_RUNNER=echo`, so cargo prints the program instead of starting it. The app was not opened.

Before (`cargo run --release --locked`), exit 101:

```
error: `cargo run` could not determine which binary to run. Use the `--bin` option to specify a binary, or the `default-run` manifest key.
available binaries: datadam, datadam-release
```

After (`cargo run --release`), exit 0, end of the output:

```
     Running `echo target/release/datadam`
target/release/datadam
```

## Other cargo commands

I read every cargo command in `README.md`, `ARCHITECTURE.md`, `ci.yml` and `release.yml`. Apart from the one that is fixed, all use `-p`, `--workspace` or (fmt) `--all`, so they do the same as before and needed no correction. The paths `target/release/datadam` and `target/debug/datadam-release` are the same too. `update_end_to_end` starts cargo itself, with `-p` for both programs.

Outside those files, left alone: the migration plan in `docs/architecture/hexagonal-advice.md:262` and the old plans in `docs/superpowers/plans/` name a bare `cargo test` and `cargo clippy`. Those now cover only the app.

## Checks on the commit (macOS)

| Check | Result |
|---|---|
| `cargo test --workspace --locked` | exit 0, 605 passed, 0 failed, plus `quit_hook` |
| `cargo clippy --workspace --all-targets --locked -- -D warnings` | exit 0 |
| `cargo fmt --all --check` | clean |

The tests ran without the `echo` runner. Not run on Linux. Tests that need a database server, the keychain or `DATADAM_TEST_UPDATE` were skipped, as always without their variables.
