# Report: architect, releases and updating

Factory: 1a7fd1d-dirty. Spec: `../spec.md` (rev. 1, `autonomous`).

The direction holds and all human decisions can be kept. The spec is ready to split into four tickets.

## For the human

- **A self-signed certificate does not avoid the keychain prompts.** Tested: macOS ties approval to the exact build.
  Expect a question per saved password after each update. Only a paid Developer ID is expected to fix that.
- **Cmd+Q skips the open-transaction warning, today already.** Found by reading winit's source, not tried in the app.
  Outside this task; I suggest a separate ticket.
- **To confirm before the first release:** the repo name after the transfer. The spec assumes `suard/nos-data-dam`.
- Three checks need the real `/Applications` and login keychain; the steps are at the end of spec section 11.

## Decided

- One signed file per platform plus a zip; the notes come from `CHANGELOG.md` and are signed too.
- Ed25519 through `ring`; our own small release tool, used the same way locally and in CI.
- The workflow has two jobs, so the app's build scripts never share a job with the key or a write token.
- One atomic swap beside the app. The old version stays until the new one has started.
- One click installs right away; automatic mode installs on quit, or at the next start if quitting skipped it.
- Settings get their own file. `connections.json` keeps its format.

## Amended from the alignment

- Web URL instead of the GitHub API (shared rate limit).
- Signature and data in one file (no false alarm while a release is being published).
- Atomic swap instead of two renames.
- A translocated or read-only `.app` still checks and explains; only a bare binary turns updating off.
- Added: an unreadable `connections.json` is set aside instead of overwritten.

## Rejected

- Self-signed certificate: work and a second secret, without the benefit.
- `reqwest`: a much larger dependency. `ureq` with its default TLS feature: brings in aws-lc-rs.
- Signature in a separate file; settings inside `connections.json`; a DMG (harder to unpack for the updater).
- Swapping only at restart for one-click updates: errors would show up when the user is no longer looking.

## Developers must not deviate from

- Verify first, parse after. No runtime override of key or URL.
- "Not newer" is refused in three places: `checked`, `prepare` and `at_start`.
- Relaunch first, quit after. A failure leaves connections and transactions alone.
- `ureq` without its `rustls` feature.
- U1's contract commit lands before U2, U3 and U4 start.

## Observed and not observed

Observed in prototypes: keychain behaviour of ad hoc and self-signed builds, swapping a running bundle, relaunching
through `open`, the GitHub redirect with `ureq` and ring, zip contents, icon conversion.
Not observed: Gatekeeper's first open, translocation (my probe was inconclusive), App Management, the keychain dialog
itself, local network permission, the workflow on GitHub.

## Safety

- Keychain tests ran under a temporary `HOME`. The real search list and default keychain were the same afterwards.
- I did read the real login keychain once, without changing it: `security dump-keychain` without the secrets, piped to
  a count of the format version. I needed the version to know whether the test was representative.
- Two test programs without a window were started through LaunchServices, which may remember their identifier
  `dev.datadam.swapproto`. The prototypes are deleted.
- GitHub was only read. No commits, no production code.

## What remains

- Orchestrator: split along spec section 10; decide on the Cmd+Q ticket.
- Architect: rev. 2 if the human's checks contradict sections 6.2 or 9.2.
