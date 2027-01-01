# License texts that crates leave out

`Datadam.app` has a file with the licenses of everything that is in it:
`Contents/Resources/Licenses.txt`, which Help > Licenses opens. `datadam-release bundle` makes it.
The texts come from the crates themselves. Some crates are published without one; their texts are here.

**One folder for each source repository**, with its texts as they are there and an `about.txt`:

```
Crates: lyon, lyon_path
Address: https://github.com/nical/lyon
Commit: 56219c95c658d4f39de7b190d98e57d5773ba241
Note: Only when there is something to tell. This line is in the file in the app too.
```

A test fails when a crate in the app has no text, and when a crate here needs none any more.

## Adding one

1. Find the commit of the version that we use: it is in `.cargo_vcs_info.json` in the folder of the crate, in
   `~/.cargo/registry/src/`.
2. Copy the license files from the repository at that commit. Change nothing in them.
3. Write `about.txt`. A second `Commit:` is for crates that come from another commit.
4. Run `cargo test -p datadam-release licenses`.

**Never make up a copyright line.** Does the repository have no text? Then take the standard text of the license
in `Cargo.toml` from [SPDX](https://github.com/spdx/license-list-data). Put the authors that `Cargo.toml` names
above it, in place of the copyright line, and say so in a `Note:`, as in `rust-block`.
