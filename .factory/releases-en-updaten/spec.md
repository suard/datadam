# Spec: releases for macOS Apple Silicon, and updating from within Datadam

- Author: architect. Rev. 1, `autonomous`. Factory: 1a7fd1d-dirty.
- Input: `alignment.md` (validated; amendments in section 2), `safety.md` (binding).
- Evidence: **observed** means seen in a throwaway prototype on macOS 26.7.3 (arm64), 2026-12-28.
  **Read** means read in source code. Anything else is design or expectation, and says so where it matters.

## 1. Problem and approach

Datadam is a bare binary: nothing to download, no version on screen, no way to update. This task adds a
`Datadam.app`, a release workflow, and an updater inside the app.

Approach: a signed release file per platform on GitHub; the update rules as a state machine in core; two ports
(where releases come from, how one is installed); thin wiring in the app; a small release tool that CI and a
developer run in the same way.

Out: Developer ID and notarization, Intel, Linux, Windows, delta updates, choosing a version, going back to an
older version, a full settings screen, pushing, tagging, the licence.

## 2. Alignment answers, validated

| # | Verdict |
|---|---|
| 1 latest release | Kept, **amended**: use the web URL `releases/latest/download/<file>`, not the API. The API allows 60 anonymous calls an hour per IP address, which a shared office address can use up. Observed: `ureq` follows this redirect on a public repo; a missing file gives 404. |
| 2 Ed25519 | Kept, **amended**: signature and data are one file. With two files, a release published between the two requests gives a false "wrong signature". |
| 3 no key | Kept. The public key is a committed file that holds only a comment today. |
| 4 not installable | Kept, **split**: a bare binary turns updating off. A real `.app` that is translocated or not writable still checks, and explains what to do. |
| 5 swap by rename | Kept, **amended**: one atomic `renamex_np(RENAME_SWAP)` instead of two renames, so there is no moment without an app. Observed: works on a running bundle. |
| 6 settings | Kept, **amended**: a separate `settings.json`. `connections.json` keeps its format. An old gap is closed too: an unreadable `connections.json` is now set aside instead of overwritten (section 7). |
| 7 code layout | Kept, plus one crate for the release tool. |
| 8 failed check | Kept. The log pane gets a line in both cases. |

**Human decisions: all can be kept.** Two facts the human must know:

1. **A self-signed certificate does not avoid the keychain prompts** (section 8). We sign ad hoc.
2. **Cmd+Q already skips the open-transaction warning.** Read: winit's default macOS menu sends `terminate:`,
   which never reaches `App::update`; not tried in the running app. It is not caused by this task and is not fixed
   here. It does mean that "install on quit" cannot be relied on, so install at start is the safety net (5.4).
   Proposed as a separate ticket.

## 3. Release format

### 3.1 Files in a release

| File | For |
|---|---|
| `Datadam-<version>-macos-arm64.zip` | people and the updater |
| `datadam-macos-arm64.update` | the updater; same name in every release |

A later platform adds its own pair. The zip is made with
`ditto -c -k --norsrc --noextattr --keepParent Datadam.app <zip>`. Observed: without those two flags the zip fills
with `._` files. A zip needs no extra crate: `/usr/bin/ditto` unpacks it, and a truncated zip gives exit code 1
(observed). The release binary zips to about 9 MB (observed).

### 3.2 `datadam-macos-arm64.update`

```
datadam-update-v1 <base64 of the 64-byte Ed25519 signature>
{"version":"0.2.0","platform":"macos-arm64","file":"Datadam-0.2.0-macos-arm64.zip","size":9123456,"sha256":"<64 lowercase hex>","notes":"…"}
```

- Signed bytes: `datadam-update-v1\n` followed by everything after the first newline, byte for byte.
- Order for a reader: at most 64 KiB, split at the first newline, check the prefix, verify, and only then parse the
  JSON. Unknown JSON fields are ignored; a breaking change gets a new prefix.
- The zip's URL is built from our own constant, version and file name. The file never supplies a URL.

### 3.3 The bundle

```
Datadam.app/Contents/Info.plist
Datadam.app/Contents/MacOS/datadam
Datadam.app/Contents/Resources/datadam.icns
```

`Info.plist`: `CFBundleIdentifier` `dev.datadam.datadam` (already the keychain service name), `CFBundleName` and
`CFBundleDisplayName` `Datadam`, `CFBundleExecutable` `datadam`, `CFBundleIconFile` `datadam`,
`CFBundlePackageType` `APPL`, `CFBundleShortVersionString` and `CFBundleVersion` = workspace version,
`LSMinimumSystemVersion` `13.0` (build with `MACOSX_DEPLOYMENT_TARGET=13.0`; only macOS 26 is tested, the README says
so), `NSHighResolutionCapable` true, `NSLocalNetworkUsageDescription` "Datadam connects to database servers on your
network."

- Icon: `assets/logo/datadam.icns`, rendered once from the SVG with `rsvg-convert` and `iconutil` and committed (about
  440 KB, observed), so CI needs no renderer. The README's logo section gets the command.
- `platform::set_app_icon` does nothing when running from a bundle.
- Sign the **whole bundle** last: `codesign --force --sign - Datadam.app`, then `codesign --verify --strict`. The
  linker's own signature covers only the binary and seals no resources (observed), so it is not enough.

### 3.4 Notes

`CHANGELOG.md` in the repo root, one `## <version>` section per release. The release tool copies that section into the
signed file and into the draft's text. A missing or empty section, or more than 8,000 characters, fails the build. If
the human edits the draft's text on GitHub, the app still shows the signed notes; the README says so.

## 4. Release tool, key and workflow

### 4.1 Crate `crates/datadam-release` (a binary; never shipped)

| Command | Does |
|---|---|
| `keygen --out <dir>` | writes `datadam-update.key` (mode 0600, refuses to overwrite), prints the public key |
| `check --tag <tag>` | tag is `v` + workspace version, changelog section present, public key present |
| `bundle --binary <path> --out <dir>` | makes and signs the `.app` (ad hoc) and the zip |
| `sign --dist <dir>` | reads `DATADAM_UPDATE_KEY`, writes the `.update` file and `notes.md`, then verifies its own result against the built-in public key |

`sign` refuses a private key whose public half is not in the committed file, and says so. It never prints the key.
A build with `DATADAM_UPDATE_URL` set (4.2) is refused by `bundle` unless `--test` is given.

### 4.2 The key

- Ed25519 in PKCS#8, one line of base64. Made by `ring` (observed: generate, sign and verify work), already in the tree.
- Public keys: `crates/datadam-infra/update-key.pub`, one base64 line per key, `#` for comments, read with
  `include_str!`. Any listed key is accepted, so a key can be replaced over two releases. No key: `Blocked::NoKey`.
- Two **compile-time** overrides for tests, read with `option_env!`: `DATADAM_UPDATE_PUBLIC_KEY` and
  `DATADAM_UPDATE_URL`. There are no runtime overrides. Plain `http` is accepted only when the URL override is a
  loopback address.
- Default base URL, one constant: `https://github.com/suard/nos-data-dam/releases`. **The repo name after the transfer
  is an assumption**; the human confirms it before the first release.
- Human steps, for the README: run `keygen` into a folder outside the repo; store the key file in a password manager;
  make a GitHub environment `release` limited to tags `v*`; `gh secret set DATADAM_UPDATE_KEY --env release < file`;
  delete the file; commit the public key.
- Losing the key: installed apps cannot update any more, and everyone downloads by hand once. Leaking it: whoever can
  also publish a release can install code on users' Macs. The README says both.

### 4.3 `.github/workflows/release.yml`

On push of tags `v*`. Top level `permissions: {}`; `concurrency` per tag, not cancelled. Two jobs, both `macos-26`
(arm64), so that third-party build scripts in the app's build never share a job with the key or a write token:

1. **build**, `contents: read`: checkout with full history and `persist-credentials: false`; the tag's commit must be
   on `main`; `check --tag`; `cargo test --workspace --locked`; clippy with `-D warnings`;
   `cargo build --release --locked -p datadam`; `bundle`; upload the zip.
2. **release**, needs build, `contents: write`, environment `release`: checkout; build the release tool; download the
   zip; `sign`; `gh release create <tag> --draft --verify-tag --notes-file notes.md` with both files. The key is in the
   environment of the `sign` step only, `GH_TOKEN` in that of the last step only.

Tag names reach a shell through `env:`, never through `${{ }}` inside a script. Rust comes from the runner's `rustup`;
no cache. Pinned actions (looked up 2026-12-28; the version goes in a comment):

| Action | Commit |
|---|---|
| `actions/checkout` v7.0.1 | `3d3c42e5aac5ba805825da76410c181273ba90b1` |
| `actions/upload-artifact` v7.0.2 | `cf430e030ddbb5b0abf93d22962f4752f3646cd9` |
| `actions/download-artifact` v8.0.2 | `9000827ccba6bdab643e8b6fd33ac0654aef8333` |

Not testable now: the workflow itself. Everything it calls is run locally, except the `gh` steps.

## 5. Core

### 5.1 Types: `domain/update.rs`

```rust
/// Exactly `major.minor.patch`: no `v`, no suffix, no leading zeros. Ordered by number.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Version { pub major: u64, pub minor: u64, pub patch: u64 }   // Display, FromStr

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Release {
    pub version: Version, pub platform: String, pub file: String,
    pub size: u64, pub sha256: String, pub notes: String,
}
impl Release {
    /// File name only `[A-Za-z0-9._-]` and not starting with a dot, 64 lowercase hex, size 1 to 200 MiB.
    pub fn check(&self) -> Result<(), UpdateError>;          // Untrusted
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub check_updates: bool,         // default true
    pub auto_update: bool,           // default false
    pub last_check: Option<u64>,     // unix seconds
}

/// Why this copy of Datadam cannot update itself. Display is the text for the user.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Blocked { NoKey, Platform, NotBundled, Translocated, NotWritable(String) }
impl Blocked { pub fn allows_check(&self) -> bool; }         // only Translocated, NotWritable

/// Shared between the download and the screen.
#[derive(Debug, Default)]
pub struct Progress { /* AtomicU64 done, AtomicBool cancelled */ }
impl Progress { pub fn add(&self, n: u64); pub fn done(&self) -> u64;
                pub fn cancel(&self); pub fn is_cancelled(&self) -> bool; }
```

### 5.2 Error and ports

```rust
// error.rs
pub enum UpdateError {
    Unreachable(String),   // no answer from the server
    NoRelease,             // the server answered 404
    Server(String),        // any other unexpected answer
    Untrusted(String),     // signature, hash, size, platform, version, identity
    Cancelled,
    DiskFull,
    Busy,                  // another Datadam is updating
    Install(String),
}

// ports.rs. All calls may block: they run off the UI thread, like SecretStore.
pub trait ReleaseSource: Send + Sync {
    /// Whether it can check at all (a public key, a known platform).
    fn ready(&self) -> Result<(), Blocked>;
    /// The newest published release for this platform; signature, `Release::check` and platform are verified.
    fn latest(&self) -> Result<Release, UpdateError>;
    /// Downloads the release's file to `to`; an `Ok` means size and hash match.
    fn fetch(&self, release: &Release, to: &Path, progress: &Progress) -> Result<(), UpdateError>;
}

pub trait Installer: Send + Sync {
    fn ready(&self) -> Result<(), Blocked>;
    /// Takes the update lock, empties the work folder, and says where the download goes.
    fn begin(&self, release: &Release) -> Result<PathBuf, UpdateError>;
    /// Unpacks and checks the download, then makes it the staged version in one step.
    fn stage(&self, release: &Release) -> Result<(), UpdateError>;
    /// The version that is staged, complete and waiting.
    fn staged(&self) -> Option<Version>;
    /// Swaps the staged version with the app on disk. On `Err` the app on disk is unchanged.
    fn install(&self) -> Result<Version, UpdateError>;
    /// Starts the app on disk as a new process.
    fn relaunch(&self) -> Result<(), UpdateError>;
    /// Removes everything the updater left behind, unless another Datadam is updating.
    fn clean_up(&self);
}

pub trait SettingsStore: Send + Sync {
    /// Defaults when there are none or they can't be read.
    fn load(&self) -> Settings;
    fn save(&self, settings: &Settings) -> Result<(), ConfigError>;
}
```

`Ports` gains `releases: Arc<dyn ReleaseSource>`, `installer: Arc<dyn Installer>` and
`settings: Arc<dyn SettingsStore>`. `testing.rs` gets `FakeReleases`, `FakeInstaller` (records its calls, can fail at
each step) and `MemorySettings`. In `testing::ports()` updating is `Blocked::NotBundled`, so existing tests keep
passing without changes. `std::path` in a port is a name, not I/O, so invariant 1 holds.

### 5.3 Rules: `usecase/update.rs`

```rust
pub enum State {
    Idle,
    Checking { asked: bool },
    Available(Release),
    Preparing { release: Release, progress: Arc<Progress>, asked: bool },
    Staged(Release),                             // installs on quit, start or Restart
    Installing { release: Release, restart: bool },
    Installed(Version),                          // on disk; waits for a restart
    Failed { release: Option<Release>, error: UpdateError },
}
pub enum Job { Check, Prepare(Release, Arc<Progress>), Install, Relaunch }
pub enum Say { UpToDate, CheckFailed(UpdateError), Log(String) }
#[derive(Default)]
pub struct Next { pub job: Option<Job>, pub say: Option<Say>, pub save: bool }   // save: write the settings

pub struct Updater { /* current, blocked, settings, state, dismissed */ }
impl Updater {
    pub fn new(current: Version, blocked: Option<Blocked>, settings: Settings) -> Self;
    pub fn state(&self) -> &State;
    pub fn settings(&self) -> &Settings;
    pub fn blocked(&self) -> Option<&Blocked>;
    pub fn current(&self) -> Version;
    pub fn notice(&self) -> bool;                // whether the strip shows
    pub fn started(&mut self, now: u64) -> Next;
    pub fn check_now(&mut self) -> Next;
    pub fn checked(&mut self, now: u64, r: Result<Release, UpdateError>) -> Next;
    pub fn update(&mut self) -> Next;            // the Update button, and Try again
    pub fn cancel(&mut self);
    pub fn prepared(&mut self, r: Result<(), UpdateError>) -> Next;
    pub fn installed(&mut self, r: Result<Version, UpdateError>) -> Next;
    pub fn restart(&mut self) -> Next;           // after the transaction question
    pub fn relaunch_failed(&mut self, e: UpdateError) -> Next;
    pub fn dismiss(&mut self);                   // Later
    pub fn set_check(&mut self, on: bool) -> Next;
    pub fn set_auto(&mut self, on: bool) -> Next;
}

/// begin, fetch, stage. Refuses a version that is not newer than `current` before anything is downloaded.
pub fn prepare(source: &dyn ReleaseSource, installer: &dyn Installer, current: Version,
               release: &Release, progress: &Progress) -> Result<(), UpdateError>;

pub enum StartStep { Continue, Relaunch, Failed(UpdateError) }
/// Before the window opens.
pub fn at_start(installer: &dyn Installer, settings: &Settings, current: Version) -> StartStep;
```

| When | What happens |
|---|---|
| `started` | `Check` if `check_updates`, checking is allowed, and the last check is 24 hours or more ago, missing, or in the future (the clock was set back) |
| `check_now` | `Check`, whatever the settings or `last_check`. While busy, staged or installed: no job, the strip shows again |
| `checked`, newer | `Available`. With `auto_update` and nothing blocked: straight to `Preparing { asked: false }` |
| `checked`, same or older | `Idle`; if asked, `UpToDate`. **An older version is never offered** |
| `checked`, error | `Idle` plus a log line; if asked, also `CheckFailed` |
| `last_check` | is saved when a server answered, also with 404 or a wrong signature. `Unreachable` does not count, so being offline does not use up the day |
| `update` | from `Available` or `Failed` with a release: `Preparing { asked: true }`. When blocked: nothing |
| `prepared` ok, asked | `Installing { restart: false }`, job `Install`: one click downloads, verifies and installs |
| `prepared` ok, automatic | `Staged` |
| `prepared` error | asked: `Failed`. Automatic: back to `Available` plus a log line. `Cancelled`: always `Available` |
| `installed` ok | `Installed`; with `restart`, also job `Relaunch` |
| `installed` error | `Failed`; the running and the installed version are untouched |
| `restart` | `Staged`: `Installing { restart: true }`. `Installed`: `Relaunch`. Else nothing |
| `set_auto(true)` in `Available` | starts `Preparing { asked: false }` |
| `set_auto(false)` in `Staged` | back to `Available`; the staged copy is not installed at quit or start |
| `dismiss` | hides the strip until the state changes or `check_now` |

`prepare` calls `clean_up` after a failure. `at_start`: nothing staged: `Continue`. Staged but not newer than
`current`, or `auto_update` off: `clean_up`, `Continue`. Otherwise `install`: ok gives `Relaunch`, `Busy` gives
`Continue`, another error gives `clean_up` and `Failed`, so a broken update is not retried at every start.

Known and accepted: the check runs at start only, so a Datadam that stays open for weeks does not check by itself.
After "Later" and a restart within a day, the notice returns with the next check.

## 6. Adapters in `datadam-infra`

### 6.1 `envelope.rs` and `releases.rs`

```rust
pub fn seal(payload: &str, key: &Ed25519KeyPair) -> String;
pub fn open<'a>(text: &'a str, keys: &[Vec<u8>]) -> Result<&'a str, UpdateError>;
pub fn public_keys() -> Vec<Vec<u8>>;
pub fn platform() -> Option<&'static str>;                              // Some("macos-arm64") on Apple Silicon
impl GitHubReleases { pub fn system() -> Self; pub fn at(base: String, keys: Vec<Vec<u8>>) -> Self; }
```

- URLs: `<base>/latest/download/datadam-<platform>.update` and `<base>/download/v<version>/<file>`.
- `ureq` with rustls and **ring**. Read: its feature `rustls` now selects aws-lc-rs, which needs a C toolchain, so use
  `default-features = false, features = ["rustls-no-provider", "rustls-webpki-roots"]` and pass the ring provider
  explicitly. Observed: this builds without aws-lc and follows the GitHub redirect. `default_provider` carries a
  deprecation; use the same `#[expect(deprecated, reason = …)]` as `datadam-postgres/src/wire.rs`.
- HTTPS only, also on redirects. Connect 10 s, first answer 20 s, and 30 s without any data ends a download. User agent
  `Datadam/<version>`; no other information is sent.
- `fetch` stops at `size` bytes, hashes while writing (`ring::digest`), checks `is_cancelled` per block, and syncs the
  file before it returns.

### 6.2 `mac_app.rs`: `MacInstaller`

`system()` finds the bundle from the path of the running program, once, at start; `at(bundle: Option<PathBuf>)` is for
tests. On other platforms an `Unsupported` installer returns `Blocked::Platform`.

`ready`: not inside `X.app/Contents/MacOS`: `NotBundled`. Path contains `/AppTranslocation/`: `Translocated`. No write
access to the bundle or its parent folder: `NotWritable(parent)`. It creates nothing.

Everything lives beside the app, on the same volume, because a swap cannot cross volumes:

```
<parent>/.datadam-update/lock                   std File::try_lock; held from begin to stage, and during install
<parent>/.datadam-update/work/                  download and unpacking; emptied by begin
<parent>/.datadam-update/ready/Datadam.app      complete and checked
<parent>/.datadam-update/previous/Datadam.app   the old version, after the swap
```

- `stage`: `ditto -x -k`; exactly one `.app`; identifier `dev.datadam.datadam`; version equals `release.version`
  (read with `plutil`); `codesign --verify --strict`; then one rename from `work` to `ready`.
- `install`: verify `ready` again, `renamex_np(…, RENAME_SWAP)`, then rename `ready` (now the old app) to `previous`.
  A volume without swap support gives an error and changes nothing; there is no second method.
- `relaunch`: `/usr/bin/open -n --env HOME=<own HOME> <bundle>`. Observed: a bundle started by LaunchServices swapped
  itself, opened the new version, and `HOME` carried over. For users it is the same value; tests need it.
- The app's own download gets no quarantine mark, because `std::fs` sets none (expected; the U3 tests assert it).

### 6.3 What can go wrong

| Situation | Result |
|---|---|
| Quit, crash or power cut while downloading | only `work` is left; the next `begin` or `clean_up` removes it |
| Crash after the swap, before the second rename | the new app is in place; `ready` holds the old version, which is not newer, so `at_start` removes it |
| Disk full | `DiskFull`, `work` removed, current app untouched |
| Two Datadams running | the lock lets one update at a time (`Busy`); the other keeps running its old version until it is restarted |
| Running app after the swap | keeps working. Observed: it still reads its own keychain items, because it stays the same process |
| macOS refuses the change ("App Management") | `Install` error that names System Settings > Privacy & Security > App Management. **Not observed**: testing it needs `/Applications` (section 11) |
| New version does not start | the old one is in `previous` until a newer version has started; the README says how to put it back |

## 7. Settings, and keeping connections safe

- `FileSettingsStore`: `settings.json` beside `connections.json`, written the same way (0600, temporary file, rename).
  An older Datadam ignores it. Missing fields get their defaults.
- `connections.json` does not change. `FileConfigStore::save` gains one rule: if a file is there that cannot be read as
  an `AppConfig`, it is first renamed to `connections-unreadable-<unix seconds>.json`. If that rename fails, the save
  fails. A missing file is normal; any other read error counts as unreadable.
- This protects from this version on. A 0.1.0 build still overwrites such a file; adjust the README's warning about
  going back to an older Datadam accordingly.

## 8. The self-signed certificate question

**Answer: it does not avoid the prompts.** Sign ad hoc; no certificate to make, store or renew.

Method: two builds of a small program that uses the same macOS keychain calls as our keyring crate, in keychains under a temporary
`HOME`, with user interaction switched off, so a prompt shows up as error -25293. The real search list and default
keychain were the same before and after.

| Observed | v2 reads what v1 saved |
|---|---|
| ad hoc, keychain format 512 | refused |
| **same self-signed certificate, format 512** | **refused** |
| same self-signed certificate, format 256 | allowed |
| self-signed, format 512, after v2 was approved | allowed |

The human's login keychain has format 512, so the third row does not apply; it is listed because a quick test in a
fresh keychain gives that misleading result. In format 512 macOS stores a `partition_id` with the exact code hash of the
program that saved the item (observed).

Expected, not observed: after each update macOS asks once per saved password; "Always Allow" with the login password
lasts until the next update. Also expected: Developer ID solves this, because the partition is then the team; and
macOS may ask again for access to the local network. The strip's notes and the README announce the keychain question.

Possible later: one keychain item for all passwords, so one question per update. Not in this task.

## 9. App and UI

### 9.1 Wiring

- `main.rs`: before iced starts, `at_start`. `Relaunch`: call `relaunch` and return; if that fails, start normally.
  The boot function returns `(App::new(…), Task::done(Message::Update(UpdateMessage::Started)))`. Do not call `update`
  in the boot function: `set_app_icon` must run after launch (see the comment in `App::update`).
- Worker: `Request::{CheckUpdate, PrepareUpdate(Release, Arc<Progress>), InstallUpdate, RelaunchUpdate, CleanUpUpdate}`
  with matching responses, through the existing `blocking`. `CleanUpUpdate` runs after `Started`, when nothing is
  staged: the new version has then proven that it starts.
- New topic module `app/updates.rs` and `Message::Update(UpdateMessage)`. Settings are saved like connections are now.
- Progress needs no stream: `is_busy` is true while checking, preparing or installing, so the existing frame
  subscription redraws and the view reads `Progress::done`.
- Restart: `PendingDiscard::Restart` goes through `ask_before_discard`, counting open transactions as `Quit` does. Then
  `Updater::restart`; **relaunch first, and only when that worked `quit()`**. If installing or relaunching fails, the app
  stays open with its connections and transactions intact.
- `quit()`: cancel a running download (iced's runtime would otherwise wait for it), and in `Staged` run `InstallUpdate`
  before the exit. A failure there does not stop quitting; `at_start` tries again.

### 9.2 Screen

New **Help** menu after View:

| Entry | |
|---|---|
| `Check for updates…` | greyed out while checking, or when blocked without checks |
| `✔ Check automatically` | |
| `✔ Update automatically` | ticking it does not tick the one above; without checks it does nothing by itself |
| `Datadam 0.1.0` | greyed out: the version |

With `NoKey`, `Platform` or `NotBundled` the first three are greyed out and one more greyed-out entry gives the reason in
at most 30 characters: `Updates: no signing key`, `Updates: not on this system`, `Updates: only in Datadam.app`.

The notice is a **strip between the menu bar and the panes**, never a dialog. It is always a layer in the column, with
height 0 when hidden: widget state goes by position (see the comment on toasts in `ui::view`).

| State | Text | Buttons |
|---|---|---|
| Available | `Datadam 0.2.0 is available` | `What's new`, `Update`, `Later` |
| Available, translocated | `Datadam 0.2.0 is available. Move Datadam to your Applications folder with Finder and open it there to update.` | `What's new`, `Later` |
| Available, not writable | `Datadam 0.2.0 is available, but you may not change <folder>. Download it from the releases page.` | `What's new`, `Copy link`, `Later` |
| Preparing | `Downloading Datadam 0.2.0… 4.1 of 8.7 MB`, progress line | `Cancel` |
| Installing | `Installing Datadam 0.2.0…` | |
| Staged | `Datadam 0.2.0 is ready. It is installed when you quit.` | `What's new`, `Restart now`, `Later` |
| Installed | `Datadam 0.2.0 is installed. Restart to use it.` | `Restart now`, `Later` |
| Failed | `Updating failed: <reason>. You can keep using this version.` | `Try again`, `Later` |

`What's new` unfolds the notes under the strip: plain text, at most 200 px high, scrollable, then `After an update macOS
may ask for your keychain password again.`

Toasts: `Datadam is up to date` / `You have the newest version, 0.1.0.`; `Could not check for updates` / the reason.
Reasons: `The update server could not be reached`, `No release has been published yet`, `The update server gave an
unexpected answer`, `The download could not be verified, so it was not installed`, `There is not enough disk space`,
`Another Datadam is updating`. Technical details go to the log pane.
Confirmation: `Restart Datadam?`, button `Roll back and restart`, otherwise the existing dialog.

## 10. Units

| Unit | Contains | Seam | Needs | QA |
|---|---|---|---|---|
| **U1** core and settings | sections 5 and 7, `Ports`, fakes, `ARCHITECTURE.md` | rules and ports; mechanics except the unreadable-file rule | | suite |
| **U2** release build | sections 3 and 4, `envelope.rs`, icon, `CHANGELOG.md`, workflow | the release files on disk; user-visible: the `.app` | U1's first commit | full |
| **U3** adapters | section 6 | `ReleaseSource`, `Installer`; replaces the user's app | U1, U2 | full |
| **U4** app | section 9, end-to-end proof, README | what the user sees | U1; the end-to-end part needs U3 | full |

- **U1's first commit is only the contracts**: `domain/update.rs`, `UpdateError`, the port traits, `Ports`, fakes, and
  placeholder adapters in `main.rs` that are `Blocked`. It lands on `main` first. Then dev-1 does U1 and U4, and dev-2
  does U2 and U3, in parallel.
- Shared files: `datadam-infra/src/lib.rs` and its `Cargo.toml` (U1, U2, U3: add lines only). `main.rs`: U4 owns it
  after the contract commit; U3 only exports `system()` constructors.
- New dependencies: `ureq` (brings `ureq-proto`, `http`, `httparse`, `utf8-zero`: 5 crates not in the lock file yet,
  observed); direct use of `ring`, `base64`, `rustls` and `libc` (for `renamex_np`), all in the lock file already. All
  in `datadam-infra` or `datadam-release`; core gets none.
- `ARCHITECTURE.md`: the new crate, the ports, `UpdateError` in invariant 7, and that the release tool may use infra.

## 11. Tests

**Core (U1), with fakes:** every row of the table in 5.3; version order (`0.10.0` > `0.9.0`) and rejected texts; 23:59
and 24:00 hours, a clock set back; not newer is refused in `checked`, `prepare` and `at_start`; a failure at each
`prepare` step cleans up; settings with missing and unknown fields; an unreadable `connections.json` survives a save
byte for byte.

**Release tool (U2), throwaway keys:** round trip of the envelope; one changed byte in signature, prefix or data is
refused; a wrong key, a missing changelog section and a wrong tag each fail with a clear message; `bundle` gives an
`.app` that passes `codesign --verify --strict` before and after the zip, with no `._` files in it.

**Adapters (U3), local server on 127.0.0.1, bundles in a temporary folder:** good path; a zip that is too long, too
short or has a wrong hash; a wrongly signed file; 404, 500, a redirect to `http`, a server that stalls; cancelling; a
bundle with another version or identifier; a read-only parent; a second lock holder; a leftover `ready` with the old
version. After each failure the current bundle is byte for byte the same.

**App (U4), simulator:** each strip state and button; the Help menu, also blocked; Restart with an open transaction
asks, Cancel keeps it, and a failed install or relaunch keeps it; focus in an open dialog survives the strip appearing.

**End to end (U4), `DATADAM_TEST_UPDATE=1`, macOS only, opens a window:** build 0.1.0 and 0.2.0 from a temporary copy
of the source with a throwaway key and a loopback URL; serve 0.2.0; start 0.1.0 with `open -n --env HOME=<temporary>`.
1. Automatic: `settings.json` has `auto_update`; wait for `ready`; stop the app by its process id; start it again;
   the bundle is then 0.2.0, runs, and has removed `.datadam-update`. Connections in that `HOME` are unchanged.
2. Same with one changed byte in the zip: 0.1.0 still starts and nothing is staged.
3. QA repeats the path by hand: Update, notes, Restart now, with an open transaction.

**For the human, on the real Mac, once there is a build.** These touch `/Applications` or the login keychain, so nobody
on the team runs them:
1. Download the zip with a browser, open Datadam from Downloads: Gatekeeper blocks it; allow it under System Settings >
   Privacy & Security > Open Anyway. Does the strip then say "Move Datadam to your Applications folder"?
2. Move it to Applications with Finder, open it, update. Does macOS show an App Management message?
3. Connect with a saved password after the update. How many keychain questions, and does "Always Allow" hold after
   quitting and reopening? Does macOS ask about the local network?

Report the answers to the architect; 1 and 2 can lead to a rev. 2 of sections 6.2 and 9.2.
