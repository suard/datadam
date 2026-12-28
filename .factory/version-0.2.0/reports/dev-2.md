# dev-2: version 0.2.0

SHA: `9f4602cdbb4ac0b07d1a66c3ff2d0b0e1193c7c2` on `factory/version-0.2.0` (one commit on 2dd7628). No tag, not pushed, nothing published.

## Done

- `Cargo.toml`: version 0.2.0.
- `Cargo.lock`: only the versions of our six crates changed (0.1.0 to 0.2.0).
- `CHANGELOG.md`: a new section above 0.1.0, which is unchanged:

```
## 0.2.0

New connections have their own menu, and icons show the type of database.

- File > New connection is now a submenu, with an icon for each type of database.
- The same icons are in the navigator, on the welcome screen and in the connection form.
- A long connection name in the navigator stays on one line.
- The mark for read only or cautious is now before the name, so it stays visible.
- In a menu, Right opens a submenu and Left closes it.
```

Every bullet is one line, because the app shows the text as typed.

## Checked against `git log v0.1.0..main`

- Each line matches the code. The one line per name applies to the navigator, so the text says that.
- Left out, because users of the app do not notice it: the fix for `cargo run`, the test for a Linux without an emoji font, and the factory records.
- Left out, because it was not in the task: the question to quit is now drawn above an open menu, and Escape answers it first (0dd3a2a). It is a small fix that a user could notice. Say so if it should be in.

## 0.1.0 elsewhere

Nothing needed correcting. The tests use 0.1.0 as an example of an older version or read the version from `Cargo.toml`. In `README.md`, "from 0.1.0 to 0.2.0" describes what the end-to-end test builds, and "for the first release, 0.1.0" is still true.

## Output of check

`cargo run --locked -p datadam-release -- check --tag v0.2.0`, on the commit, exit 0:

```
Ready to release 0.2.0
```

## Checks on the commit (macOS)

| Check | Result |
|---|---|
| `cargo test --workspace --locked` | exit 0, 605 passed, 0 failed, plus `quit_hook` |
| `cargo clippy --workspace --all-targets --locked -- -D warnings` | exit 0 |
| `cargo fmt --all --check` | clean |

Not run: Linux, and the tests that need a database server, the keychain or `DATADAM_TEST_UPDATE`. That last one includes the whole update from 0.1.0 to 0.2.0.
