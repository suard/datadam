# Paste a database URL: implementation plan

**Goal:** one action fills in the connection dialog from a database URL.

**Spec:** [the design](../specs/2026-12-31-paste-database-url-design.md)

**Architecture:** what a URL means is a pure rule in `datadam-core`. The dialog asks for the clipboard
with a `DialogAction` and gets the parts back as a message, so it does no I/O. `app/clipboard.rs` is the
only place that reads the clipboard: iced owns it (on Wayland it belongs to the window), so an adapter
in `datadam-infra` could not implement a port for it.

## Constraints

- `datadam-core` gets no dependency, so it decodes percent-encoding itself.
- The text of the clipboard is never in a log, an error or debug output of the parts.
- "Accept invalid certificates" is never turned on.
- Existing Tab order stays; the button is a stop only while it is enabled.

## Tasks

1. **Parser**, `datadam-core/src/domain/database_url.rs`:
   `find_url(&str)` for a paste in a field and `find_any(&str)` for the button, both
   `-> Result<ConnectionParts, NotFound>`, and `ConnectionParts::driver_after(DriverKind)`.
   Tests: every form of the spec, odd passwords, text that is no URL, no password in `Debug`.
2. **Key**, `ui/focus.rs`: `on_paste(content, message)` for a paste that no field used.
3. **Dialog**, `ui/connection_dialog.rs`: `DialogMessage::{Paste, ClipboardRead, ClipboardHasText}`,
   `DialogAction::ReadClipboard(Paste)`, the button, `on_paste` on every field but Password.
4. **App**, `app/clipboard.rs` and `platform.rs`: read, and check for text when the dialog opens, the
   window gets the focus, or a field copied something. Tests go through `App::update`.
5. **Docs**: README, CHANGELOG and the table in ARCHITECTURE.

## Review focus

- A second URL without a password, after one with: the password stays only for the same server and user (spec).
- An email address or a web link on the clipboard is no database URL.
- A test that still runs while a URL is filled in must not report on the old fields as if on the new.
- A dialog that closed before the clipboard answered.
