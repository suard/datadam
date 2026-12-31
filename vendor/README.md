# The code of others

## cosmic-text

It lays out text for iced. This is version 0.15.0 as published on crates.io, the
one that iced 0.14 uses, with one repair of our own.

- **Where it comes from:** `cosmic-text-0.15.0.crate`, with SHA-256
  `173852283a9a57a3cbe365d86e74dc428a09c50421477d5ad6fe9d9509e37737`. Only what
  the build needs is here: `src`, `Cargo.toml` and both licences.
- **Why:** Datadam has it keep shaped words, which makes scrolling through emoji
  fast. It kept them without the direction in which they are read. A `<` that was
  first drawn in Hebrew or Arabic text was then drawn as `>` in other text too.
- **What is ours:** the direction is a part of `ShapeRunKey`. The commit that
  added this folder has the published files, so `git log -p vendor/cosmic-text`
  shows every change.
- **Vulnerabilities:** `cargo deny` does not see them for this copy, as it does not
  come from crates.io. Look for its name on <https://rustsec.org/advisories/> when
  you change something here, and before a release.
- **When it can go:** when iced uses a version with the repair. It is known there
  as <https://github.com/pop-os/cosmic-text/issues/568>. Then remove this folder,
  and `[patch.crates-io]` and `exclude` in the `Cargo.toml` of the workspace.
