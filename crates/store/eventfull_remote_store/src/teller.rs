//! The listeners of a folder told of what a reader found, on a thread of its own ([Teller]).

use std::io;
use std::sync::mpsc::{SyncSender, sync_channel};

/// Tells soon, on a thread of its own: a reader may hold locks that a listener takes. The thread ends once this is dropped.
pub(crate) struct Teller(SyncSender<()>);

impl Teller {
    /// Calls `tell` for the asks of [Self::tell_soon].
    pub(crate) fn new(tell: impl Fn() + Send + 'static) -> io::Result<Self> {
        let (ask, asked) = sync_channel(1);
        let run = move || {
            while asked.recv().is_ok() {
                tell();
            }
        };
        std::thread::Builder::new().name("eventfull-remote-tell".to_owned()).spawn(run)?;
        Ok(Self(ask))
    }

    /// Have the listeners told after this call.
    pub(crate) fn tell_soon(&self) {
        // full: an ask nobody took yet, whose telling comes after this call too. The thread ends only after this is dropped
        // or a listener panicked, which then tells nobody any more, as on the threads that fetch.
        _ = self.0.try_send(());
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::channel;
    use std::time::Duration;

    use super::*;

    #[test]
    fn an_ask_during_a_telling_is_told_after_it() {
        let ((began, begun), (go, may_go)) = (channel(), channel());
        let teller = Teller::new(move || {
            began.send(()).expect("the test listens");
            may_go.recv().expect("the test lets it go");
        })
        .expect("a thread");
        teller.tell_soon();
        begun.recv().expect("told");
        for _ in 0..3 {
            teller.tell_soon();
        }
        go.send(()).expect("it waits");
        begun.recv().expect("told again");
        go.send(()).expect("it waits");
        drop(teller);
        assert!(
            begun.recv_timeout(Duration::from_secs(600)).is_err(),
            "three asks are one telling, then the thread ends"
        );
    }
}
