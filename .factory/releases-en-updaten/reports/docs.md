# docs: check of the texts on releases and updating

- Checked: `5b9eadfe11a4ef57ff5b06928238ca9352e9970b` (`factory/releases-en-updaten/u4`), read-only, no commits
- Factory blueprint: 1a7fd1d-dirty
- Result: 15 findings. 1 to 4 should be fixed before the first release; 5 to 11 are worth doing in the same edit; 12 to 15 are small.
- Line numbers are those of the checked commit. "Replace" and "Add" blocks are the exact text.

## Fix before the first release

### 1. Wrong: the warning about losing connections names the wrong version. `README.md:364-367`

The first release **is** 0.1.0 (`Cargo.toml`, `CHANGELOG.md:6`). It reads PostgreSQL connections and sets an unreadable
file aside (`config_file.rs`, `set_aside_unreadable`). The README says that going back to 0.1.0 can lose connections.
Only builds from source made before that change do that; they called themselves 0.1.0 too, and nobody could download them.
Spec 7 has the same assumption ("a 0.1.0 build still overwrites such a file"). The text is also in the wrong
place: under the limitations of PostgreSQL. Replace with:

```markdown
- **An older Datadam that you built yourself can lose your connections.** Builds from before the first
  release (28 December 2026) that cannot read `connections.json` start with an empty list and overwrite
  the file at the next save. Copy the file first. Every released version keeps a file it cannot read,
  as `connections-unreadable-<time>.json` in the same folder.
```

### 2. Missing: the repo has to be public before the "Once" steps. `README.md:222-236`

That it is not public yet is known; the README does not say that it must be. Two things depend on it:

- Datadam downloads without logging in, so it cannot see releases of a private repo.
- Step 4 asks for a required reviewer. GitHub: "If you are on a GitHub Free, GitHub Pro, or GitHub Team plan, required
  reviewers are only available for public repositories."
  ([source](https://docs.github.com/en/actions/reference/workflows-and-actions/deployments-and-environments))

Also missing: the address is in this README too (line 18), and "Prevent self-review" must stay off. With it on, whoever
pushes the tag cannot approve, so a single owner is stuck. Replace step 1 with:

```markdown
1. Make sure this repo has its final name and is public. Datadam downloads updates without logging in,
   and on most GitHub plans step 4 needs a public repo. Then check the address in `RELEASES_URL` in
   `crates/datadam-core/src/domain/update.rs`, and in [Installing on macOS](#installing-on-macos).
   Installed apps keep looking at that address.
```

In step 4, replace "**with yourself as required reviewer**, and give it the key:" with:

```markdown
**with yourself as required reviewer** (leave "Prevent self-review" off, or you cannot approve your own
release), and give it the key:
```

### 3. Unclear: what the owner does for the very first release. `README.md:249-254`

Step 1 says to set the version and add a changelog section, but both are there already for 0.1.0. Someone who follows it
literally releases 0.2.0 first. I ran it: with only a public key added, `check --tag v0.1.0` says `Ready to release 0.1.0`.
The public key must also be on `main` before the tag, and there is no command for the tag. Replace steps 1 and 2 with:

````markdown
1. Set `version` in `Cargo.toml` (three numbers, such as `0.2.0`), and add a section `## <version>` to
   `CHANGELOG.md`. For the first release, 0.1.0, both are there already. Then run
   `cargo run -p datadam-release -- check --tag v<version>`: it says what is missing, and updates
   `Cargo.lock`. Commit that file too, or the release build stops.
2. Merge to `main`, with the public key in it, and put the tag on that commit:

   ```bash
   git switch main && git pull
   git tag v<version> && git push origin v<version>
   ```
````

### 4. Wrong order: after going back, Datadam can update itself to the broken version again. `README.md:47-54`

Turning *Update automatically* off is mentioned only for downloading an older version. It is needed just as much after
putting the old one back: with the setting on, the next check offers the same release and prepares it
(`checked`, `prepare_by_itself`). "First" is also impossible when the new version does not start. The old one has to be
open for it, and turning it off then also stops an update that is under way (`set_auto`, `prepared`). Replace from step 2
to the end of the section with:

```markdown
2. Move the `Datadam.app` in that folder to Applications, and choose *Replace*.
3. Open it, and turn Help > Update automatically off. Otherwise it installs the same new version again.
   Turn it on again when there is a newer one.

Once the new version has started, that copy is gone. Then download an older version from the releases
page, put it in Applications, and do step 3 as well.
```

## Do in the same edit

### 5. Missing: *Update automatically* needs *Check automatically*. `README.md:33-35`

With *Check automatically* off nothing is found by itself, so nothing is installed by itself (spec 9.2 says so, the menu
does not). Replace both bullets with:

```markdown
- Help > Check automatically (on by default) is the check at the start. With it off, Datadam only looks
  when you choose Check for updates….
- Help > Update automatically (off by default) downloads a new version as soon as a check finds one, and
  installs it when you quit, or at the next start. It needs Check automatically to work by itself. It
  never closes Datadam while you work.
```

### 6. Unclear: the first open. `README.md:21-22`

The first message offers to throw the app away, and **Open Anyway** is not there before the first try. Apple's pages
name the buttons "Move to Trash" and "Done", say that Open Anyway is there "for about an hour after you try to open the
app", and that the login password is asked
([1](https://support.apple.com/en-us/102445), [2](https://support.apple.com/guide/mac-help/mh40616/mac)).
Not tried with Datadam: that is the human's check 1 in spec 11. Replace step 3 with:

```markdown
3. Open Datadam. It is not signed with an Apple Developer ID, so macOS blocks it the first time. Choose
   **Done**, not *Move to Trash*. Then go to System Settings > Privacy & Security, scroll down, choose
   **Open Anyway** and confirm with your password. That button is there for about an hour after you
   tried to open Datadam.
```

### 7. Missing: what to do when a release fails or turns out bad. After `README.md:256`

The owner can get stuck here: a tag is used up after a failed build, and Datadam never offers an older version
(`checked`), so removing a bad release does not help people who have it. Also, "publish it as the latest release" does
not say what to check. In step 3, replace "Check the draft and publish it as the latest release: from then on Datadam
finds it." with the first block, and add the second after the list:

```markdown
Check that the draft has two files, `Datadam-<version>-macos-arm64.zip` and
`datadam-macos-arm64.update`, and that the app in the zip opens. Then publish it as the latest release,
not as a pre-release: from then on Datadam finds it.
```

```markdown
**When the workflow fails**, nothing is published. If it was a passing problem, run the failed jobs again.
Otherwise fix it on `main`, delete the draft if there is one, remove the tag with
`git tag -d v<version> && git push origin --delete v<version>`, and do step 2 again. Never reuse the tag
of a release that was published.

**When a published release is bad**, publish a fixed one with a higher version. Datadam never offers an
older version, so deleting the release only stops others from getting it.
```

### 8. Unclear: making the files by hand. `README.md:261-263`

The commands need `<dir>/datadam-update.key`, which step 5 of "Once" deletes. It does not say when this is useful or which
files to publish: `dist` also gets `Datadam.app` and `notes.md`. Replace the paragraph with:

```markdown
To make the files by hand, for when the workflow cannot run, you need a Mac with Apple Silicon and the key
file from your password manager. Do steps 1 and 2 first. Start without a `dist` folder: `bundle` never
replaces an app or zip that is already there. (Build the tool before you give it the key: `cargo run`
would show the key to every program that takes part in compiling.) Publish the zip and the `.update`
file from `dist`, with `notes.md` as the text, and delete the key file again.
```

### 9. Unclear, and alarming: "They are stored in …" reads as the passwords. `README.md:65-66`

The lines before it are about passwords "never written to the config file"; then "They are stored in
`~/.config/datadam/connections.json`". What is stored there are the connections. For a Mac it only says "the default config
directory", while line 43 sends people to that folder. The path below follows from `private_file.rs` and the `directories`
crate. Replace the two lines with:

```markdown
  The connections themselves are in `connections.json`: in
  `~/Library/Application Support/dev.datadam.datadam/` on macOS and `~/.config/datadam/` on Linux; on
  Windows in the default config directory.
```

And `README.md:43` with:

```markdown
- Settings are in `settings.json`, beside `connections.json` in
  `~/Library/Application Support/dev.datadam.datadam/`. An update keeps both files.
```

### 10. Missing: "you may not change <folder>". After `README.md:41`

The strip then has no Update button (`ui/updates.rs`, `NotWritable`). This happens to someone without administrator
rights, or when another user installed Datadam. Add:

```markdown
- If Datadam says that you may not change the folder it is in, you cannot update it there. Ask an
  administrator to install the new version, or move Datadam to a folder of your own, such as
  `Applications` in your home folder.
```

### 11. Too absolute: "Nothing about you or your databases is sent." `README.md:31`

Every request has the user agent `Datadam/<version>` (`releases.rs:104`), and GitHub sees the IP address, as with any
download. Replace the sentence with:

```markdown
Datadam gets updates from GitHub, which sees your IP address and your version of Datadam, and nothing
about your databases.
```

## Small

### 12. `CHANGELOG.md:3-4`: "at most 8,000 characters" reads as if longer notes are cut off

They stop the release (`notes.rs`). "Plain text" also deserves its consequence. Replace with:

```markdown
One `## <version>` section per release. The release tool puts that section in the signed update file and
in the draft on GitHub, and stops when it is missing, empty or longer than 8,000 characters. Datadam
shows it as plain text, so Markdown such as `**bold**` or a link appears as you typed it.
```

### 13. `README.md:166-168`: "build it yourself" does not say what you need

Line 24 sends Intel, Linux and Windows users here. Nothing says that Rust is needed, or that such a build does not update
itself. iced and keyring need Rust 1.88 or newer; the repo sets no minimum, and I built with 1.101. Add above the code block:

```markdown
You need a current stable [Rust](https://rustup.rs) (on a Mac also Apple's command line tools:
`xcode-select --install`) and a copy of this repo. Datadam does not update a program you built this way:
get the new source and build again.
```

### 14. `ARCHITECTURE.md`: three gaps about updating

- **Table, after line 70.** It covers the rules and the screen, not the adapters or the release build. Add:

```markdown
| change how a release is found, downloaded or verified | `releases.rs` and `envelope.rs` in `datadam-infra` |
| change how the app on disk is replaced | `mac_app.rs` in `datadam-infra` |
| change what is in a release | `datadam-release`, and `.github/workflows/release.yml` |
```

- **Lines 79-80.** Not all adapter tests are skipped: those for updating always run, against a server on 127.0.0.1 and
  temporary folders. The end-to-end test is missing. Replace the bullet with:

```markdown
- Adapters: tests in their own crate. Those that need a database server or the real keychain are skipped
  unless their environment variables are set (see the README). Those for updating always run, with a
  local server and temporary folders, and never use the internet.
- A whole update with the real app: `update_end_to_end` in `datadam-release`, skipped unless
  `DATADAM_TEST_UPDATE` is set.
```

- **Lines 45-47.** Installing a waiting version happens before the window opens, outside the worker (`before_start`). Rule 5
  is about `update`, so it is not broken, but a reader will wonder. Add at the end of rule 5:

```markdown
   Before the window opens there is no worker yet: `before_start` installs a version that waits.
```

### 15. Duplicated text

- **`README.md:324-332`, "Rules for contributors"**, repeats `ARCHITECTURE.md` rules 1 to 6 and already differs: it says that I/O
  runs through the worker, without the exceptions of rule 5. Replace the list under the heading with the text below. This
  removes text, so it needs the orchestrator's agreement.

```markdown
The rules, and where a change goes, are in [ARCHITECTURE.md](ARCHITECTURE.md). Read it before you add a
crate, a dependency or a new kind of I/O.
```

- **`README.md:219-220`** repeats lines 15 and 21. Replace with: `A release is for macOS on Apple Silicon only.`
- **`README.md:15`**: "asks for macOS 13" is unclear. Replace "Datadam asks for macOS 13 or newer" with "Datadam needs macOS 13 or newer".
- **`README.md:287-288`**: the list of use cases lacks `transaction`. Replace "fk_cache, passwords," with "fk_cache, passwords, transaction,".

## Checked and right

- The steps, permissions, approval, draft and file names in "Releasing" match `release.yml` and the release tool.
- Run with a throwaway key in a clone in my scratchpad: `keygen`; `check` without a key, for 0.1.0, and for 0.2.0 without
  and with notes; that `check` updates `Cargo.lock`, after which `--locked` works; that `0.2` and `0.2.0-beta` are refused.
- Read against the code: once a day, the menu names, the strip, Restart now with an open transaction, installing on quit or
  at the start, the folder of the previous version, the App Management text, replacing the key over two releases.

## Not checked

- I did not build the app or run `bundle`, `sign` or the end-to-end test. `qa-u2.md`, `reviewer-2-u2.md` and `dev-1-u4.md`
  report those as working.
- The workflow on GitHub, the Gatekeeper messages, App Management and `/Applications`: for the human.
- `README.md:96-97` says that quitting with an open transaction asks first. Spec 2 read in the code of winit that Cmd+Q skips
  that question. D2 makes it a separate ticket; until it is fixed, that README line may be untrue for Cmd+Q.
