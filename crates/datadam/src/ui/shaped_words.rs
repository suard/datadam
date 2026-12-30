//! Keeps the words that were just shaped, so that the same ones are not shaped
//! again for each cell and each frame. It matters most for emoji: the font of
//! the app has none, and finding one that does means going through all others.

use iced::advanced::graphics::text::font_system;

/// Scrolling handles a few messages for each frame. The words of a frame only
/// have to last until the next one.
const KEPT_UPDATES: u64 = 10;

/// Forgets the words that were not shaped lately, which nothing else does. For
/// every update of the app.
pub fn forget_old() {
    if let Ok(mut fonts) = font_system().write() {
        fonts.raw().shape_run_cache.trim(KEPT_UPDATES);
    }
}
