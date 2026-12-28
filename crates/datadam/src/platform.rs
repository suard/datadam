//! Platform-specific bits.

#[cfg(target_os = "macos")]
use std::path::Path;

/// Shows the Datadam icon in the Dock and the app switcher.
///
/// macOS takes the icon from an app bundle and ignores window icons, so when
/// Datadam runs as a plain binary (e.g. `cargo run`) it would otherwise show
/// the generic "exec" icon. Does nothing in a bundle, which has its own icon.
/// Must run on the main thread; elsewhere it does nothing.
#[cfg(target_os = "macos")]
pub fn set_app_icon() {
    use objc2::AllocAnyThread;
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSApplication, NSImage};
    use objc2_foundation::NSData;

    const PNG: &[u8] = include_bytes!("../../../assets/logo/datadam-icon-512.png");

    if std::env::current_exe().is_ok_and(|program| in_bundle(&program)) {
        return;
    }
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let data = NSData::with_bytes(PNG);
    if let Some(image) = NSImage::initWithData(NSImage::alloc(), &data) {
        let app = NSApplication::sharedApplication(mtm);
        unsafe { app.setApplicationIconImage(Some(&image)) };
    }
}

/// Whether `program` is inside an app bundle: `X.app/Contents/MacOS/program`.
#[cfg(target_os = "macos")]
fn in_bundle(program: &Path) -> bool {
    let mut folders = program.ancestors().skip(1);
    let mut next = || folders.next();
    next().is_some_and(|dir| dir.ends_with("MacOS"))
        && next().is_some_and(|dir| dir.ends_with("Contents"))
        && next().is_some_and(|dir| dir.extension().is_some_and(|e| e == "app"))
}

#[cfg(not(target_os = "macos"))]
pub fn set_app_icon() {}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[test]
    fn only_a_program_inside_an_app_has_an_icon_of_its_own() {
        let bundled = |path: &str| in_bundle(Path::new(path));
        assert!(bundled("/Applications/Datadam.app/Contents/MacOS/datadam"));
        assert!(bundled("/tmp/My copy.app/Contents/MacOS/datadam"));
        assert!(!bundled("/src/datadam/target/debug/datadam"));
        assert!(!bundled("/Applications/Datadam.app/datadam"));
        assert!(!bundled("/src/Contents/MacOS/datadam"));
        assert!(!bundled("datadam"));
    }
}
