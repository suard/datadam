//! Stopping an export that runs. Either it is stopped, or it is done: never
//! something in between, whichever threads the two come from.

use std::pin::pin;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU8, Ordering};
use std::task::{Poll, Waker};

/// Why a stopped export gave nothing.
pub const STOPPED: &str = "The tab or its connection was closed.";

const RUNNING: u8 = 0;
const FINISHING: u8 = 1;
const STOPPED_NOW: u8 = 2;

/// Belongs to one export.
#[derive(Debug, Default)]
pub struct Stop {
    state: AtomicU8,
    /// Who waits for it in [`Self::unless_stopped`].
    waiting: Mutex<Option<Waker>>,
}

impl Stop {
    /// Stops the export, unless it was stopped or is finishing already.
    /// Returns whether this did it.
    pub fn stop(&self) -> bool {
        let stopped = self.leave_running(STOPPED_NOW);
        if let Some(waker) = self.waiting.lock().unwrap().take() {
            waker.wake();
        }
        stopped
    }

    /// The last moment to stop it is over: what comes now is seen by others.
    /// Returns `false` when it was stopped, and then it must not go on.
    pub fn finish(&self) -> bool {
        self.leave_running(FINISHING)
    }

    pub fn is_stopped(&self) -> bool {
        self.state.load(Ordering::SeqCst) == STOPPED_NOW
    }

    fn leave_running(&self, to: u8) -> bool {
        self.state
            .compare_exchange(RUNNING, to, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
    }

    /// Does `work`, and drops it where it is once this is stopped: then the
    /// answer is `None`.
    pub async fn unless_stopped<T>(&self, work: impl Future<Output = T>) -> Option<T> {
        let mut work = pin!(work);
        std::future::poll_fn(|cx| {
            // Before looking, so that no stop is missed.
            *self.waiting.lock().unwrap() = Some(cx.waker().clone());
            if self.is_stopped() {
                return Poll::Ready(None);
            }
            work.as_mut().poll(cx).map(Some)
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;
    use std::task::{Context, Wake};

    use super::*;

    #[test]
    fn it_is_stopped_or_done_and_stays_so() {
        let stop = Stop::default();
        assert!(!stop.is_stopped());
        assert!(stop.stop() && stop.is_stopped());
        assert!(!stop.stop(), "once");
        assert!(!stop.finish());

        let done = Stop::default();
        assert!(done.finish());
        assert!(!done.stop() && !done.is_stopped());
    }

    #[derive(Default)]
    struct Woken(AtomicBool);

    impl Wake for Woken {
        fn wake(self: Arc<Self>) {
            self.0.store(true, Ordering::SeqCst);
        }
    }

    #[test]
    fn stopping_ends_work_that_waits() {
        /// Tells when it is dropped.
        struct Held<'a>(&'a AtomicBool);
        impl Drop for Held<'_> {
            fn drop(&mut self) {
                self.0.store(true, Ordering::SeqCst);
            }
        }
        let (stop, dropped) = (Stop::default(), AtomicBool::new(false));
        let woken = Arc::new(Woken::default());
        let waker = woken.clone().into();
        let mut cx = Context::from_waker(&waker);
        {
            let held = Held(&dropped);
            let mut waits = Box::pin(stop.unless_stopped(async move {
                let _held = held;
                std::future::pending::<()>().await;
            }));
            assert!(waits.as_mut().poll(&mut cx).is_pending());
            assert!(!woken.0.load(Ordering::SeqCst));
            stop.stop();
            assert!(woken.0.load(Ordering::SeqCst));
            assert_eq!(waits.as_mut().poll(&mut cx), Poll::Ready(None));
            drop(waits);
            assert!(dropped.load(Ordering::SeqCst));
        }
        // It does not even begin.
        let mut late = Box::pin(stop.unless_stopped(async { panic!("it began") }));
        assert_eq!(late.as_mut().poll(&mut cx), Poll::<Option<()>>::Ready(None));
    }
}
