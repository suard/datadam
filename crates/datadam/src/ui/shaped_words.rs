//! Keeps the words that were just shaped, so that the same ones are not shaped
//! again for each cell and each frame. It matters most for emoji: the font of
//! the app has none, and finding one that does means going through all others.

use std::sync::Mutex;

use iced::advanced::graphics::text::{Version, cosmic_text, font_system};

/// Scrolling handles a few messages for each frame. The words of a frame only
/// have to last until the next one.
const KEPT_UPDATES: u64 = 10;

/// The fonts that the kept words were shaped with.
static FONTS: Mutex<Option<Version>> = Mutex::new(None);

/// Forgets the words that were not shaped lately, which nothing else does. For
/// every update of the app. Forgets all of them when a font was added, as they
/// may have been shaped with another one in its place.
pub fn forget_old() {
    let (Ok(mut fonts), Ok(mut shaped_with)) = (font_system().write(), FONTS.lock()) else {
        return;
    };
    let version = Some(fonts.version());
    let words = &mut fonts.raw().shape_run_cache;
    if *shaped_with == version {
        words.trim(KEPT_UPDATES);
    } else {
        *words = cosmic_text::ShapeRunCache::default();
        *shaped_with = version;
    }
}
