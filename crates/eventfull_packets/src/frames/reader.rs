//! The thread that reads the groups a [TapeFrames](super::TapeFrames)' `poll_` calls missed, newest ask first.

use std::collections::VecDeque;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;

use eventfull_core::{RunId, TrackId};
use eventfull_store::Store;

use super::{Counts, Inner, read_group};

/// Groups asked and not read yet: past this many the oldest asks are dropped, and a lane asks again at its next layout.
pub(super) const GROUPS_ASKED_MAX: usize = 256;

/// Called from the reader thread after it read a group the `poll_` calls missed: a host repaints. It must not hold the
/// index, whose drop joins the thread.
pub type Ready = Arc<dyn Fn() + Send + Sync>;

/// The asks, behind the reader's lock.
#[derive(Default)]
struct Asks {
    /// Groups to read, the newest ask first
    asked: VecDeque<usize>,
    ready: Option<Ready>,
    stop: bool,
}

/// What the reader thread and the index share.
#[derive(Default)]
pub(super) struct Reader {
    asks: Mutex<Asks>,
    changed: Condvar,
}

impl Reader {
    fn locked(&self) -> MutexGuard<'_, Asks> {
        self.asks.lock().expect("no panic holds the reader's asks")
    }

    /// Ask for group `g`, before the asks already made.
    pub(super) fn ask(&self, g: usize) {
        let mut asks = self.locked();
        if asks.asked.front() == Some(&g) {
            return;
        }
        asks.asked.retain(|a| *a != g);
        asks.asked.push_front(g);
        asks.asked.truncate(GROUPS_ASKED_MAX);
        drop(asks);
        self.changed.notify_all();
    }

    /// Call `ready` after each read from now on.
    pub(super) fn set_ready(&self, ready: Option<Ready>) {
        self.locked().ready = ready;
    }

    /// Groups asked and not read yet.
    pub(super) fn asked(&self) -> usize {
        self.locked().asked.len()
    }

    /// Stop the thread after the read it is in.
    pub(super) fn stop(&self) {
        self.locked().stop = true;
        self.changed.notify_all();
    }

    /// Waits for the next ask; None once stopped.
    fn next(&self) -> Option<usize> {
        let asks = self.locked();
        let mut asks = self
            .changed
            .wait_while(asks, |a| !a.stop && a.asked.is_empty())
            .expect("no panic holds the reader's asks");
        if asks.stop {
            return None;
        }
        asks.asked.pop_front()
    }

    fn ready(&self) -> Option<Ready> {
        self.locked().ready.clone()
    }
}

/// What the reader thread reads with.
pub(super) struct Job {
    pub(super) store: Arc<Store>,
    pub(super) place: (RunId, TrackId),
    pub(super) inner: Arc<Mutex<Inner>>,
    pub(super) reader: Arc<Reader>,
    pub(super) counts: Arc<Counts>,
}

/// Starts the reader thread; it reads with a file of its own, so the index's lock is held only to look and to keep.
pub(super) fn spawn(job: Job) -> std::io::Result<JoinHandle<()>> {
    std::thread::Builder::new().name("eventfull-frame-groups".to_owned()).spawn(move || {
        let mut file = None;
        while let Some(g) = job.reader.next() {
            let Some(at) = lock(&job.inner).to_read(g) else { continue };
            let read = read_group(&job.store, job.place, &mut file, at);
            job.counts.background.fetch_add(1, Ordering::Relaxed);
            lock(&job.inner).took(at, read);
            if let Some(ready) = job.reader.ready() {
                ready();
            }
        }
    })
}

fn lock(inner: &Mutex<Inner>) -> MutexGuard<'_, Inner> {
    inner.lock().expect("the frame index's lock is not poisoned")
}
