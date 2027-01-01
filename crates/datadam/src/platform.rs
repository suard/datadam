//! Platform-specific bits.

use std::fmt;
#[cfg(target_os = "macos")]
use std::path::Path;
use std::sync::Arc;
#[cfg(target_os = "macos")]
use std::sync::{Mutex, PoisonError};

#[cfg(target_os = "macos")]
use iced::futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};

/// The user logs out, restarts or shuts down, and macOS waits for Datadam to
/// say whether that can go on.
#[derive(Clone)]
pub struct Logout(Arc<dyn Fn(bool) + Send + Sync>);

impl Logout {
    pub fn new(answer: impl Fn(bool) + Send + Sync + 'static) -> Self {
        Self(Arc::new(answer))
    }

    /// `true` ends this app and lets the logout go on; `false` cancels it.
    /// Must run on the main thread.
    pub fn answer(self, go_on: bool) {
        (self.0)(go_on);
    }
}

impl fmt::Debug for Logout {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Logout")
    }
}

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
        // SAFETY: only unsafe because no image might not be allowed, and there is
        // one. The application retains it. This is the main thread.
        unsafe { app.setApplicationIconImage(Some(&image)) };
    }
}

/// Whether there is text on the clipboard. Asks only which kinds of content it
/// has: macOS can warn the user about an app that reads the content. Must run on
/// the main thread.
#[cfg(target_os = "macos")]
pub fn clipboard_has_text() -> bool {
    use objc2_app_kit::{NSPasteboard, NSPasteboardTypeString};

    let kinds = NSPasteboard::generalPasteboard().types();
    // SAFETY: a constant of AppKit, which is there as long as the app runs.
    let text = unsafe { NSPasteboardTypeString };
    // Without an answer there may be text.
    kinds.is_none_or(|kinds| kinds.containsObject(text))
}

/// Where [`should_quit`] sends that macOS wants Datadam to quit.
#[cfg(target_os = "macos")]
static QUIT: Mutex<Option<UnboundedSender<Option<Logout>>>> = Mutex::new(None);

/// Every time macOS wants Datadam to quit, once [`watch_quitting`] has run.
#[cfg(target_os = "macos")]
pub fn quit_requests() -> UnboundedReceiver<Option<Logout>> {
    let (sender, receiver) = unbounded();
    *QUIT.lock().unwrap_or_else(PoisonError::into_inner) = Some(sender);
    receiver
}

/// Lets macOS ask Datadam before it quits: with Cmd+Q, from the menu bar or
/// the Dock, or at a logout. Otherwise macOS ends the process at once, with
/// any open transaction. Returns whether that worked.
///
/// macOS asks the delegate of the application. That is winit's, which has no
/// answer and does not accept another delegate, so its class gets the method.
/// A winit that has an answer itself, or no delegate, makes this return
/// `false`; the test `quit_hook` then fails.
///
/// Must run on the main thread, after winit started; elsewhere it does nothing.
#[cfg(target_os = "macos")]
pub fn watch_quitting() -> bool {
    use objc2::runtime::{AnyObject, Imp, Sel};
    use objc2::{MainThreadMarker, ffi, sel};
    use objc2_app_kit::{NSApplication, NSApplicationTerminateReply as Reply};

    type ShouldQuit = extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject) -> Reply;

    let Some(mtm) = MainThreadMarker::new() else {
        return false;
    };
    let Some(delegate) = NSApplication::sharedApplication(mtm).delegate() else {
        return false;
    };
    let delegate: &AnyObject = (*delegate).as_ref();
    let class: *const _ = delegate.class();
    // SAFETY: the function has the signature of `applicationShouldTerminate:`,
    // and "Q@:@" describes that: it returns an NSUInteger and takes the
    // receiver, the selector and the application. So it is called as what it is,
    // and not as the `Imp` without arguments. The class is that of a live object,
    // and a class from winit is never removed. The runtime copies the text.
    let added = unsafe {
        let method = std::mem::transmute::<ShouldQuit, Imp>(should_quit);
        let selector = sel!(applicationShouldTerminate:);
        ffi::class_addMethod(class.cast_mut(), selector, method, c"Q@:@".as_ptr())
    };
    added.as_bool()
}

#[cfg(not(target_os = "macos"))]
pub fn watch_quitting() -> bool {
    false
}

/// `applicationShouldTerminate:`. Datadam decides later, in `App::update`.
///
/// "Later" is also something macOS can be told, but then a second request to
/// quit ends the app at once, without asking. So it only hears that at a
/// logout, which it would cancel otherwise. In other cases it hears "no", and
/// Datadam quits by itself.
#[cfg(target_os = "macos")]
extern "C-unwind" fn should_quit(
    _delegate: *mut objc2::runtime::AnyObject,
    _selector: objc2::runtime::Sel,
    _app: *mut objc2::runtime::AnyObject,
) -> objc2_app_kit::NSApplicationTerminateReply {
    use objc2_app_kit::NSApplicationTerminateReply as Reply;
    use objc2_foundation::NSAppleEventManager;

    let event = NSAppleEventManager::sharedAppleEventManager().currentAppleEvent();
    let logout = event
        .is_some_and(|event| is_logout(&event))
        .then(|| Logout::new(answer_logout));
    let reply = match logout {
        Some(_) => Reply::TerminateLater,
        None => Reply::TerminateCancel,
    };
    let sender = QUIT.lock().unwrap_or_else(PoisonError::into_inner);
    match &*sender {
        Some(sender) if sender.unbounded_send(logout).is_ok() => reply,
        // Nobody listens, so nothing would ever quit.
        _ => Reply::TerminateNow,
    }
}

/// Whether this request to quit comes from logging out, restarting or shutting
/// down: only then macOS gives a reason.
#[cfg(target_os = "macos")]
fn is_logout(event: &objc2_foundation::NSAppleEventDescriptor) -> bool {
    use objc2::rc::Retained;
    use objc2_foundation::NSAppleEventDescriptor;

    let reason = u32::from_be_bytes(*b"why?"); // kAEQuitReason
    // SAFETY: takes a four-letter code, an `u32`, and returns a descriptor that
    // `msg_send!` retains, or nil.
    let reason: Option<Retained<NSAppleEventDescriptor>> =
        unsafe { objc2::msg_send![event, attributeDescriptorForKeyword: reason] };
    reason.is_some()
}

#[cfg(target_os = "macos")]
fn answer_logout(go_on: bool) {
    use objc2::MainThreadMarker;
    use objc2_app_kit::NSApplication;

    if let Some(mtm) = MainThreadMarker::new() {
        NSApplication::sharedApplication(mtm).replyToApplicationShouldTerminate(go_on);
    }
}

/// Shows Datadam in front of the other apps, also when it was hidden. Must run
/// on the main thread; elsewhere it does nothing.
#[cfg(target_os = "macos")]
pub fn come_forward() {
    use objc2::MainThreadMarker;
    use objc2_app_kit::NSApplication;

    if let Some(mtm) = MainThreadMarker::new() {
        let app = NSApplication::sharedApplication(mtm);
        app.unhide(None);
        #[allow(deprecated)] // `activate` needs macOS 14.
        app.activateIgnoringOtherApps(true);
    }
}

#[cfg(not(target_os = "macos"))]
pub fn come_forward() {}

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
    fn a_logout_is_told_from_an_ordinary_quit() {
        use objc2::msg_send;
        use objc2::rc::Retained;
        use objc2_foundation::NSAppleEventDescriptor;

        let code = |letters: &[u8; 4]| u32::from_be_bytes(*letters);
        let none: Option<&NSAppleEventDescriptor> = None;
        // SAFETY: the arguments have the types that the method asks for; -1
        // and 0 stand for any return id and transaction.
        let event: Retained<NSAppleEventDescriptor> = unsafe {
            msg_send![
                objc2::class!(NSAppleEventDescriptor),
                appleEventWithEventClass: code(b"aevt"),
                eventID: code(b"quit"),
                targetDescriptor: none,
                returnID: -1i16,
                transactionID: 0i32,
            ]
        };
        assert!(!is_logout(&event), "Quit in the Dock");
        let reason = NSAppleEventDescriptor::descriptorWithEnumCode(code(b"rlgo"));
        // SAFETY: as above.
        let () = unsafe {
            msg_send![&event, setAttributeDescriptor: &*reason, forKeyword: code(b"why?")]
        };
        assert!(is_logout(&event));
    }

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
