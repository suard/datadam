# Updating

How Datadam updates itself on macOS, what macOS may ask, where your settings are, and how to go back.
Installing is in the [README](../README.md#installing-on-macos).

Datadam looks for a new version every time it starts, once a day while it stays open, and when you
choose Help > Check for updates…. A strip under the menu bar then offers it. **Update** downloads,
checks and installs it; the new version runs after a restart, and Restart now asks first when a
transaction is still open. Datadam gets updates from GitHub, which sees your IP address and your
version of Datadam, and nothing about your databases.

- Help > Check automatically (on by default) is the check at the start and the daily one. With it off,
  Datadam only looks when you choose Check for updates….
- Help > Update automatically (off by default) downloads a new version as soon as a check finds one, and
  installs it when you quit, or at the next start. It needs Check automatically to work by itself. It
  never closes Datadam while you work.
- **After an update macOS may ask for your keychain password once**: Datadam has no Apple Developer
  ID, so macOS sees every version as another program. Choose *Always Allow*; that lasts until the
  next update. With *Allow* it asks again at the next start. A password that was saved with version
  0.3.0 or older asks once more, when you first use it. macOS may also ask again whether Datadam may
  use the local network.
- If macOS stops the update, allow Datadam under System Settings > Privacy & Security >
  App Management.
- If Datadam says that you may not change the folder it is in, you cannot update it there. Ask an
  administrator to install the new version, or move Datadam to a folder of your own, such as
  `Applications` in your home folder.
- Updating works only in `Datadam.app`, not in a program you built with `cargo`.
- Settings are in `settings.json`, beside `connections.json` in
  `~/Library/Application Support/dev.datadam.datadam/`. An update keeps both files. A value in
  `settings.json` that means nothing gets its default, and Datadam names it when it starts. When the
  whole file can't be read, Datadam says so and starts with the defaults; the file is kept as
  `settings-unreadable-<time>.json` once you change a setting.
- **An older Datadam that you built yourself can lose your connections.** Builds of the source
  from before 28 December 2026 that cannot read `connections.json` start with an empty list and
  overwrite the file at the next save. Copy the file first. Every released version keeps a file it
  cannot read, as `connections-unreadable-<time>.json` in the same folder.

## Going back to the previous version

An update keeps the version it replaced until the new one has started. If the new version does not
start, put the old one back. For a Datadam in Applications:

1. In Finder, choose Go > Go to Folder… and enter `/Applications/.datadam-update/previous`.
2. Move the `Datadam.app` in that folder to Applications, and choose *Replace*.
3. Open it, and turn Help > Update automatically off. Otherwise it installs the same new version again.
   Turn it on again when there is a newer one.

Once the new version has started, that copy is gone. Then download an older version from the releases
page, put it in Applications, and do step 3 as well.
