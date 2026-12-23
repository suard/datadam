//! Platform-specific bits.

/// Shows the Datadam icon in the Dock and the app switcher.
///
/// macOS takes the icon from an app bundle and ignores window icons, so when
/// Datadam runs as a plain binary (e.g. `cargo run`) it would otherwise show
/// the generic "exec" icon. Must run on the main thread; elsewhere it does
/// nothing.
#[cfg(target_os = "macos")]
pub fn set_app_icon() {
    use objc2::AllocAnyThread;
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSApplication, NSImage};
    use objc2_foundation::NSData;

    const PNG: &[u8] = include_bytes!("../../../assets/logo/datadam-icon-512.png");

    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let data = NSData::with_bytes(PNG);
    if let Some(image) = NSImage::initWithData(NSImage::alloc(), &data) {
        let app = NSApplication::sharedApplication(mtm);
        unsafe { app.setApplicationIconImage(Some(&image)) };
    }
}

#[cfg(not(target_os = "macos"))]
pub fn set_app_icon() {}
