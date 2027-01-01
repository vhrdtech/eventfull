//! The thread of a store that reads the late items a frame has no time for ([LateRead::Frame]).
//!
//! One thread, started when a track is asked for and ended when none is left. It reads a track some chunks at a time, so
//! what is over the range asked for is shown before the rest, and holds the store only while it reads. A read of it waits
//! for bytes of another PC; closing the store calls it back.

use std::collections::BTreeMap;
use std::panic::AssertUnwindSafe;
use std::sync::{Arc, Weak};
use std::thread::JoinHandle;

use eventfull_core::{RunId, TrackId};
use eventfull_time::TickSpan;

use super::late::{By, LateRead};
use crate::files::ReadWait;
use crate::marks::Marks;
use crate::store::Inner;
use crate::sync::Mutex;

/// Chunks read before the thread looks again at what is asked for.
const CHUNKS_A_TURN: usize = 64;

type Key = (RunId, TrackId);

/// What the thread is asked for.
pub(crate) struct LateFills(Mutex<Fills>);

#[derive(Default)]
struct Fills {
    /// The tracks to read, each with the range that comes first
    asks: BTreeMap<Key, TickSpan>,
    wait: Option<ReadWait>,
    /// The thread that works, and those before it that have not ended yet
    threads: Vec<JoinHandle<()>>,
    is_working: bool,
    is_stopped: bool,
}

impl LateFills {
    pub(crate) fn new(marks: Marks) -> Self {
        Self(Mutex::new(marks.lock("late.fills"), Fills::default()))
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Fills> {
        self.0.held("no panic holds the late items asked for")
    }

    /// Have the late items of `key` read, those over `first` before the others.
    pub(super) fn ask(&self, store: &Arc<Inner>, key: Key, first: TickSpan) {
        {
            let mut f = self.lock();
            if f.is_stopped {
                return;
            }
            f.asks.insert(key, first);
            if f.is_working {
                return;
            }
            f.is_working = true;
        }
        let of = Arc::downgrade(store);
        // no thread to be had: the next frame asks again
        let Ok(thread) = std::thread::Builder::new().name("eventfull-late".to_owned()).spawn(move || work(&of)) else {
            self.lock().is_working = false;
            return;
        };
        let mut f = self.lock();
        if f.is_stopped {
            // stopped since: the thread finds nothing asked for and ends
            drop(f);
            join(thread);
            return;
        }
        // one before it found nothing asked for and has ended or is about to
        f.threads.retain(|t| !t.is_finished());
        f.threads.push(thread);
    }

    /// Read what lies over `first` before the rest of `key`, where it is asked for already.
    pub(super) fn put_first(&self, key: Key, first: TickSpan) {
        if let Some(range) = self.lock().asks.get_mut(&key) {
            *range = first;
        }
    }

    /// The next track to read; None when the thread is to end.
    fn next(&self) -> Option<(Key, TickSpan, ReadWait)> {
        let mut f = self.lock();
        let ask = f.asks.first_key_value().filter(|_| !f.is_stopped).map(|(k, first)| (*k, *first));
        let Some((key, first)) = ask else {
            (f.is_working, f.wait) = (false, None);
            return None;
        };
        let wait = ReadWait::stopping();
        f.wait = Some(wait.clone());
        Some((key, first, wait))
    }

    fn done(&self, key: Key) {
        self.lock().asks.remove(&key);
    }

    /// Reads nothing more, calls back the read that waits and waits for the thread.
    pub(crate) fn stop(&self) {
        let threads = {
            let mut f = self.lock();
            f.is_stopped = true;
            f.asks.clear();
            if let Some(w) = &f.wait {
                w.end();
            }
            std::mem::take(&mut f.threads)
        };
        threads.into_iter().for_each(join);
    }
}

/// Waits for `thread`, unless it is the caller: the last holder of a store may be its own thread.
fn join(thread: JoinHandle<()>) {
    if thread.thread().id() != std::thread::current().id() {
        // a thread that panicked has nothing left to stop
        _ = thread.join();
    }
}

/// Reads the tracks asked for until there is none.
fn work(store: &Weak<Inner>) {
    let mut seen = None;
    loop {
        let Some(inner) = store.upgrade() else { return };
        let Some((key, first, wait)) = inner.late_fills.next() else {
            return;
        };
        let turn = || inner.late_for(key, LateRead::Chunks { max: CHUNKS_A_TURN, first }, By::Filler);
        // a panic is a fault of this program: the track is left as it is read so far
        let read = std::panic::catch_unwind(AssertUnwindSafe(|| wait.read(turn)));
        let (is_done, now) = match &read {
            Ok(Ok(Some(late))) => (late.unread() == 0 || late.is_away(), Some((key, late.version(), late.unread() == 0))),
            // it did not read, or its writer is gone: whoever looks again asks again
            _ => (true, None),
        };
        if is_done {
            inner.late_fills.done(key);
        }
        if now.is_some() && now != seen {
            seen = now;
            inner.raise();
        }
    }
}
