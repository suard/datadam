//! Whether macOS still reaches Datadam through the winit that iced uses. A
//! program of its own, as it needs the main thread. It opens no window.

#[cfg(target_os = "macos")]
fn main() {
    use datadam::platform::{quit_requests, watch_quitting};
    use iced_winit::winit::event_loop::EventLoop;
    use iced_winit::winit::platform::macos::{ActivationPolicy, EventLoopBuilderExtMacOS as _};
    use objc2::runtime::AnyObject;
    use objc2::{MainThreadMarker, msg_send, sel};
    use objc2_app_kit::{NSApplication, NSApplicationTerminateReply as Reply};

    let _winit = EventLoop::builder()
        .with_activation_policy(ActivationPolicy::Prohibited)
        .with_activate_ignoring_other_apps(false)
        .build()
        .unwrap();
    let app = NSApplication::sharedApplication(MainThreadMarker::new().unwrap());
    let ask = || -> Reply {
        let delegate = app.delegate().expect("winit has a delegate");
        let delegate: &AnyObject = (*delegate).as_ref();
        // SAFETY: the signatures of `respondsToSelector:`, which every object
        // has, and of `applicationShouldTerminate:`, which is only called when it
        // is there. Both are called on the main thread.
        unsafe {
            let answers: bool = msg_send![
                delegate,
                respondsToSelector: sel!(applicationShouldTerminate:)
            ];
            assert!(answers, "macOS would quit without asking");
            msg_send![delegate, applicationShouldTerminate: &*app]
        }
    };

    assert!(watch_quitting(), "see `watch_quitting` in platform.rs");
    assert_eq!(ask(), Reply::TerminateNow, "nobody listens yet");
    let mut requests = quit_requests();
    assert_eq!(ask(), Reply::TerminateCancel, "Datadam quits by itself");
    let request = requests.try_recv().expect("a request to quit");
    assert!(request.is_none(), "not a logout");
    println!("test quit_hook ... ok");
}

#[cfg(not(target_os = "macos"))]
fn main() {}
