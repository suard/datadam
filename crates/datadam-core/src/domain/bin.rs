use std::any::Any;
use std::sync::mpsc::{Receiver, Sender, channel};

/// Where data goes to be freed: freeing a million rows takes a while, and the
/// last one to use them can be the UI thread. Without a receiver it is freed in
/// place.
#[derive(Clone, Debug)]
pub struct Bin(Sender<Box<dyn Any + Send>>);

impl Bin {
    /// With what it gets, for a thread that drops it.
    pub fn new() -> (Self, Receiver<Box<dyn Any + Send>>) {
        let (bin, thrown_away) = channel();
        (Self(bin), thrown_away)
    }

    pub(super) fn free(&self, data: impl Any + Send) {
        // An error has the data, and drops it here.
        let _ = self.0.send(Box::new(data));
    }
}
