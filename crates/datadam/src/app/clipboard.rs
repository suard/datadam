//! Reading the clipboard, for the connection dialog. Not behind a port: iced
//! owns the clipboard, and on Wayland only the window can reach it.

use super::*;
use crate::ui::connection_dialog::Paste;

impl App {
    /// Reads the clipboard for the dialog, because the user pastes.
    pub(super) fn read_clipboard(&mut self, paste: Paste) {
        let read = iced::clipboard::read();
        self.tasks
            .push(read.map(move |text| Message::Dialog(paste.clone().answer(text))));
    }

    /// Tells the dialog, if it is open, whether there is something to paste.
    pub(super) fn check_clipboard(&mut self) {
        if self.dialog.is_some() {
            let answer =
                has_text().map(|has| Message::Dialog(DialogMessage::ClipboardHasText(has)));
            self.tasks.push(answer);
        }
    }

    /// Another app can have copied something.
    pub(super) fn window_focused(&mut self) -> Task<Message> {
        self.check_clipboard();
        Task::none()
    }
}

/// Whether there is text on the clipboard. macOS can warn the user about an app
/// that reads it, so there only the kinds of content are asked for.
#[cfg(target_os = "macos")]
fn has_text() -> Task<bool> {
    // On the main thread.
    let ask = |id| window::run(id, |_| crate::platform::clipboard_has_text());
    window::latest().and_then(ask)
}

#[cfg(not(target_os = "macos"))]
fn has_text() -> Task<bool> {
    iced::clipboard::read().map(|text| text.is_some_and(|t| !t.is_empty()))
}
