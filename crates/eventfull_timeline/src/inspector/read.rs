//! What a window reads of the store, read off the UI's thread: a frame asks, and draws what has been read so far.

use std::sync::mpsc::{Receiver, TryRecvError, sync_channel};

use egui::Context;

use crate::wake::Waker;

/// What a [`Reader`] has for a frame.
#[derive(Debug)]
pub(crate) enum Reading<'a, T> {
    /// The first read has not ended.
    Waiting,
    /// The newest value read. A newer one may be on its way.
    Ready(&'a T),
    /// Why the last read gave nothing.
    Failed(&'a str),
}

impl<T> Copy for Reading<'_, T> {}

impl<T> Clone for Reading<'_, T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<'a, T> Reading<'a, T> {
    /// The value, once read.
    pub(crate) fn ready(self) -> Option<&'a T> {
        match self {
            Self::Ready(v) => Some(v),
            Self::Waiting | Self::Failed(_) => None,
        }
    }
}

/// One value read on a thread of its own, and read again when its key changes.
///
/// At most one read runs at a time: a key that changes during one is read after it, and only the newest.
#[derive(Debug)]
pub(crate) struct Reader<K, T> {
    /// What the value held, or the one on its way, was read for.
    key: Option<K>,
    on_its_way: Option<Receiver<Result<T, String>>>,
    held: Option<Result<T, String>>,
    /// How many values were taken, failures among them.
    taken: u64,
    /// The window that waits for the value on its way.
    waker: Waker,
}

impl<K, T> Default for Reader<K, T> {
    fn default() -> Self {
        Self {
            key: None,
            on_its_way: None,
            held: None,
            taken: 0,
            waker: Waker::default(),
        }
    }
}

impl<K: PartialEq, T: Send + 'static> Reader<K, T> {
    /// The value for `key`, `read` off this thread where it was not read yet. The window of `ctx` draws again when it
    /// has been; until then the value read before stays.
    pub(crate) fn get(&mut self, ctx: &Context, key: K, read: impl FnOnce() -> Result<T, String> + Send + 'static) -> Reading<'_, T> {
        self.waker.aim(ctx);
        if let Some(on_its_way) = &self.on_its_way {
            match on_its_way.try_recv() {
                Ok(value) => self.take(value),
                Err(TryRecvError::Empty) => return self.reading(),
                Err(TryRecvError::Disconnected) => self.take(Err("the read broke off".to_owned())),
            }
            self.on_its_way = None;
        }
        if self.key.as_ref() != Some(&key) {
            self.key = Some(key);
            match spawn(self.waker.clone(), read) {
                Ok(on_its_way) => self.on_its_way = Some(on_its_way),
                Err(e) => self.take(Err(format!("no thread to read on: {e}"))),
            }
        }
        self.reading()
    }

    fn take(&mut self, value: Result<T, String>) {
        self.held = Some(value);
        self.taken += 1;
    }

    /// The number of the value held, 0 before the first: what is made of a value is made again when it changes. The
    /// key does not tell, as the value of the key before stays while the next is read.
    pub(crate) fn taken(&self) -> u64 {
        self.taken
    }

    /// Whether a read is on its way whose value no frame has taken yet.
    pub(crate) fn is_reading(&self) -> bool {
        self.on_its_way.is_some()
    }

    /// What has been read so far; asks for nothing.
    pub(crate) fn reading(&self) -> Reading<'_, T> {
        match &self.held {
            None => Reading::Waiting,
            Some(Ok(v)) => Reading::Ready(v),
            Some(Err(e)) => Reading::Failed(e),
        }
    }
}

/// Runs `read` here: a browser page has no other thread. The window draws again, as after a read on a thread.
#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
fn spawn<T>(waker: Waker, read: impl FnOnce() -> Result<T, String>) -> std::io::Result<Receiver<Result<T, String>>> {
    let (to_window, on_its_way) = sync_channel(1);
    // the receiver is held here and has room for the one value
    to_window.send(read()).ok();
    waker.wake();
    Ok(on_its_way)
}

/// Runs `read` on a named thread and wakes the window of `waker` when it ends, however it ends.
#[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
fn spawn<T: Send + 'static>(
    waker: Waker,
    read: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> std::io::Result<Receiver<Result<T, String>>> {
    struct Repaint(Waker);
    impl Drop for Repaint {
        fn drop(&mut self) {
            self.0.wake();
        }
    }
    let (to_window, on_its_way) = sync_channel(1);
    let repaint = Repaint(waker);
    std::thread::Builder::new().name("inspector-read".into()).spawn(move || {
        // dropped after the value is sent, and on a panic too
        let _repaint = repaint;
        let to_window = to_window;
        // a window closed meanwhile no longer takes it
        to_window.send(read()).ok();
    })?;
    Ok(on_its_way)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc::channel;
    use std::time::Duration;

    use super::*;

    /// Asks for `key` until the reader's value is `want`.
    fn until(r: &mut Reader<u8, u8>, key: u8, want: u8) {
        for _ in 0..1000 {
            if matches!(r.get(&Context::default(), key, move || Ok(key)), Reading::Ready(v) if *v == want) {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("the value for {key} never came");
    }

    #[test]
    fn a_key_is_read_once_and_the_last_value_stays_while_the_next_is_read() {
        let (ctx, count) = (Context::default(), Arc::new(AtomicUsize::new(0)));
        let mut r = Reader::default();
        let (go, wait) = channel::<()>();
        let n = Arc::clone(&count);
        let first = r.get(&ctx, 1, move || {
            n.fetch_add(1, Ordering::Relaxed);
            wait.recv().expect("the test lets it go");
            Ok(1)
        });
        assert!(matches!(first, Reading::Waiting), "a frame does not wait for the read");
        go.send(()).expect("the read waits");
        until(&mut r, 1, 1);
        assert_eq!(count.load(Ordering::Relaxed), 1);

        let (go, wait) = channel::<()>();
        let second = r.get(&ctx, 2, move || wait.recv().map(|()| 2).map_err(|e| e.to_string()));
        assert!(matches!(second, Reading::Ready(1)), "the value read before stays");
        let during = r.get(&ctx, 3, || panic!("a second read started beside the first"));
        assert!(matches!(during, Reading::Ready(1)));
        go.send(()).expect("the read waits");
        until(&mut r, 3, 3);
    }

    #[test]
    fn the_number_of_the_value_changes_with_the_value_and_not_with_the_key() {
        let ctx = Context::default();
        let mut r = Reader::default();
        assert_eq!(r.taken(), 0);
        until(&mut r, 1, 1);
        assert_eq!(r.taken(), 1);
        let (go, wait) = channel::<()>();
        r.get(&ctx, 2, move || wait.recv().map(|()| 2).map_err(|e| e.to_string()));
        assert_eq!(r.taken(), 1, "the value of the key before stays");
        go.send(()).expect("the read waits");
        until(&mut r, 2, 2);
        assert_eq!(r.taken(), 2);
    }

    /// A read begun in one window and ended after its timeline moved to another wakes the one that waits for it.
    #[test]
    fn a_read_on_its_way_wakes_the_window_moved_to() {
        let (old, new) = (Context::default(), Context::default());
        let woken = |ctx: &Context| {
            let (tell, told) = channel::<()>();
            // a context no longer listened to is no fault of the test
            ctx.set_request_repaint_callback(move |_| tell.send(()).unwrap_or_default());
            told
        };
        let (old_woken, new_woken) = (woken(&old), woken(&new));
        let mut r = Reader::default();
        let (go, wait) = channel::<()>();
        r.get(&old, 1, move || wait.recv().map(|()| 1_u8).map_err(|e| e.to_string()));
        assert!(matches!(r.get(&new, 1, || panic!("read twice")), Reading::Waiting), "still on its way");
        go.send(()).expect("the read waits");
        new_woken.recv_timeout(Duration::from_secs(30)).expect("the new window is woken");
        assert!(old_woken.try_recv().is_err(), "the old one is not");
        assert!(matches!(r.get(&new, 1, || panic!("read twice")), Reading::Ready(1)), "the value is not lost");
    }

    #[test]
    fn a_read_that_fails_or_panics_says_so() {
        let ctx = Context::default();
        let failed = |read: fn() -> Result<u8, String>| {
            let mut r = Reader::default();
            for _ in 0..1000 {
                if let Reading::Failed(why) = r.get(&ctx, 0, read) {
                    return why.to_owned();
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            panic!("the read never ended");
        };
        assert_eq!(failed(|| Err("no such run".to_owned())), "no such run");
        assert_eq!(failed(|| panic!("on purpose")), "the read broke off");
    }
}
