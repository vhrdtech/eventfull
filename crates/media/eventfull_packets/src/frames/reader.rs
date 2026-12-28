//! The thread that reads what a [TapeFrames](super::TapeFrames)' `poll_` calls missed, newest ask first, and between
//! them the keys left, which number the keys.

use std::collections::VecDeque;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;

use eventfull_core::{RunId, TrackId};
use eventfull_store::{ReadWait, Store};

use crate::error::PacketTrackError;
use crate::key_tape::KeyTape;
use crate::read::TrackFile;

use super::{AWAY_PAUSE, Counts, Inner, Need, RestRead, ToRead, read_group, read_late, read_part};

/// Asks not read yet: past this many the oldest asks are dropped, and a lane asks again at its next layout.
pub(super) const ASKS_MAX: usize = 256;

/// Called from the reader thread after it read what a `poll_` call missed, or failed to for good: a host repaints. It must
/// not hold the index, whose drop joins the thread.
pub type Ready = Arc<dyn Fn() + Send + Sync>;

/// What a `poll_` call asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Query {
    /// This frame.
    Frame(u64),
    /// The frame at this tick.
    At(i64),
    /// Frame 0's start.
    First,
}

/// The asks, behind the reader's lock.
#[derive(Default)]
struct Asks {
    /// What was asked, the newest first, each with what it lacked: several asks that lack one read are one
    asked: VecDeque<(Need, Query)>,
    /// Keys are left to read
    rest: bool,
    ready: Option<Ready>,
    stop: bool,
}

/// What the thread does next.
enum Work {
    Ask(Query),
    /// Read on in the keys left.
    Rest,
}

/// What the reader thread and the index share.
#[derive(Default)]
pub(super) struct Reader {
    asks: Mutex<Asks>,
    changed: Condvar,
    /// The thread's reads for asks, called back when it is stopped
    wait: ReadWait,
    /// Its reads of the keys left, called back by an ask too
    rest_wait: ReadWait,
}

impl Reader {
    fn locked(&self) -> MutexGuard<'_, Asks> {
        self.asks.lock().expect("no panic holds the reader's asks")
    }

    /// Ask for `query`, which lacks `need`, before the asks already made.
    pub(super) fn ask(&self, need: Need, query: Query) {
        let mut asks = self.locked();
        if asks.asked.front().is_some_and(|(n, _)| *n == need) {
            return;
        }
        asks.asked.retain(|(n, _)| *n != need);
        asks.asked.push_front((need, query));
        asks.asked.truncate(ASKS_MAX);
        // under the lock: the thread lets its reads of the keys wait again only where nothing is asked
        self.rest_wait.end();
        drop(asks);
        self.changed.notify_all();
    }

    /// Read the keys left when nothing is asked.
    pub(super) fn ask_rest(&self) {
        self.locked().rest = true;
        self.changed.notify_all();
    }

    /// Call `ready` after each read from now on.
    pub(super) fn set_ready(&self, ready: Option<Ready>) {
        self.locked().ready = ready;
    }

    /// Asks not begun to read.
    pub(super) fn asked(&self) -> usize {
        self.locked().asked.len()
    }

    /// Stop the thread after the read it is in, which waits for no other PC any more.
    pub(super) fn stop(&self) {
        self.locked().stop = true;
        self.changed.notify_all();
        self.wait.end();
        self.rest_wait.end();
    }

    /// Ask again after the asks made, the bytes being away, and pause: nothing comes sooner for asking at once.
    fn later(&self, need: Need, query: Query) {
        let mut asks = self.locked();
        if !asks.asked.iter().any(|(n, _)| *n == need) {
            asks.asked.push_back((need, query));
            asks.asked.truncate(ASKS_MAX);
        }
        let paused = self.changed.wait_timeout_while(asks, AWAY_PAUSE, |a| !a.stop);
        drop(paused.expect("no panic holds the reader's asks"));
    }

    /// Read on in the keys left after a pause, their bytes being away, or at once after the ask that called them back.
    fn rest_later(&self) {
        let mut asks = self.locked();
        asks.rest = true;
        let paused = self.changed.wait_timeout_while(asks, AWAY_PAUSE, |a| !a.stop && a.asked.is_empty());
        drop(paused.expect("no panic holds the reader's asks"));
    }

    /// Waits for what to do next; None once stopped.
    fn next(&self) -> Option<Work> {
        let asks = self.locked();
        let mut asks = self
            .changed
            .wait_while(asks, |a| !a.stop && !a.rest && a.asked.is_empty())
            .expect("no panic holds the reader's asks");
        if asks.stop {
            return None;
        }
        if let Some((_, query)) = asks.asked.pop_front() {
            return Some(Work::Ask(query));
        }
        asks.rest = false;
        self.rest_wait.again();
        Some(Work::Rest)
    }

    fn tell(&self) {
        let ready = self.locked().ready.clone();
        if let Some(ready) = ready {
            ready();
        }
    }
}

/// What the reader thread reads with.
pub(super) struct Job {
    pub(super) store: Arc<Store>,
    pub(super) place: (RunId, TrackId),
    pub(super) inner: Arc<Mutex<Inner>>,
    pub(super) keys: Arc<Mutex<Option<Arc<KeyTape>>>>,
    pub(super) reader: Arc<Reader>,
    pub(super) counts: Arc<Counts>,
}

/// Starts the reader thread; it reads with a file of its own, so the index's lock is held only to look and to keep.
pub(super) fn spawn(job: Job) -> std::io::Result<JoinHandle<()>> {
    std::thread::Builder::new().name("eventfull-frame-groups".to_owned()).spawn(move || {
        let mut file = None;
        while let Some(work) = job.reader.next() {
            match work {
                Work::Ask(query) => job.serve(&mut file, query),
                Work::Rest => job.read_on(),
            }
        }
    })
}

impl Job {
    /// Read what `query` lacks until it is answered: the parts of the keys that lead to its group, then the group.
    fn serve(&self, file: &mut Option<TrackFile>, query: Query) {
        let mut step = 0;
        loop {
            let (need, to_read) = {
                let mut inner = self.inner();
                let Some(need) = inner.missing(query, step) else { break };
                // none where its read failed before: the calls answer none
                let Some(to_read) = inner.to_read(need, false) else { break };
                (need, to_read)
            };
            step += 1;
            let is_away = match to_read {
                ToRead::Part(i, part) => {
                    let read = self.reader.wait.read(|| read_part(&self.store, &self.keys, part));
                    self.inner().took_part(i, read).is_err_and(|e| e.is_away())
                }
                ToRead::Group(at) => {
                    let read = self.reader.wait.read(|| read_group(&self.store, self.place, file, at));
                    let is_away = read.as_ref().is_err_and(PacketTrackError::is_away);
                    self.inner().took(at, read);
                    if !is_away {
                        self.counts.background.fetch_add(1, Ordering::Relaxed);
                    }
                    is_away
                }
            };
            if is_away {
                self.reader.later(need, query);
                return;
            }
        }
        self.reader.tell();
    }

    /// Read the next of the keys left.
    fn read_on(&self) {
        let (rest, missed) = {
            let mut inner = self.inner();
            let rest = inner.rest();
            // read by a call since: whoever missed a number asks again
            (rest, rest.is_none() && inner.numbers_missed.take().is_some())
        };
        let Some(rest) = rest else {
            if missed {
                self.reader.tell();
            }
            return;
        };
        let is_away = match rest {
            RestRead::Late => {
                let read = self.reader.rest_wait.read(|| read_late(&self.store, &self.keys));
                let is_away = read.as_ref().is_err_and(PacketTrackError::is_away);
                self.inner().took_late(read);
                is_away
            }
            RestRead::Part(i, part) => {
                let read = self.reader.rest_wait.read(|| read_part(&self.store, &self.keys, part));
                self.inner().took_part(i, read).is_err_and(|e| e.is_away())
            }
        };
        if is_away {
            self.reader.rest_later();
            return;
        }
        let mut inner = self.inner();
        inner.check_late();
        let (left, tells) = (inner.rest().is_some(), inner.tells_numbers());
        drop(inner);
        if left {
            self.reader.ask_rest();
        }
        if tells {
            self.reader.tell();
        }
    }

    fn inner(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().expect("the frame index's lock is not poisoned")
    }
}
