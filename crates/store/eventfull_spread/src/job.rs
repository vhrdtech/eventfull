//! A track counted on a thread of its own: [Job].

use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};

use eventfull_core::{RunId, TrackId};
use eventfull_store::{LateRead, Store};
use exact_units::Magnitude;
use ww_self::ApiBundleOwned;
use ww_version::FullVersionOwned;

use crate::counter::{Counter, Error, Open, Progress, What};
use crate::detail::Detail;
use crate::spread::Spread;

/// Called from the counting thread when a [Report] is there to take; it must not block for long, as the count waits.
pub type Wake = Arc<dyn Fn() + Send + Sync>;

/// Where a [Job] is.
#[derive(Debug)]
pub enum State {
    /// Values are left to count.
    Counting,
    /// Everything the run holds is counted, and it is still written: the count goes on with what comes.
    Following,
    /// The whole track is counted.
    Done,
    /// Cancelled: what was counted until then stays.
    Cancelled,
    /// A read failed: what was counted until then stays.
    Failed(Error),
}

impl State {
    /// Whether the thread is through: no other report follows.
    pub fn is_end(&self) -> bool {
        matches!(self, Self::Done | Self::Cancelled | Self::Failed(_))
    }
}

/// What a [Job] has counted so far.
#[derive(Debug)]
pub struct Report {
    /// Where the job is.
    pub state: State,
    /// How far the count is.
    pub progress: Progress,
    /// A spread for each field, or each value of a sample; none before the first piece.
    pub spreads: Vec<Spread>,
    /// The same along time, and more by the kind of track; None before the first piece.
    pub detail: Option<Detail>,
    /// What 1 of the counted numbers is worth in the unit of the track's items.
    pub worth: Magnitude,
    /// Items a run kept in memory dropped before they were counted.
    pub dropped: u64,
}

/// What the counting thread and its owner share.
struct Mailbox {
    report: Arc<Report>,
    /// Whether the owner took the report
    taken: bool,
    cancelled: bool,
    /// Whether the store changed since the thread last looked
    changed: bool,
}

struct Shared {
    mailbox: Mutex<Mailbox>,
    /// Notified on a change of the store, on cancel and when a report is taken
    woken: Condvar,
    wake: Wake,
}

impl Shared {
    /// The mailbox. No code panics while it holds it, and its fields are each valid by themselves.
    fn mailbox(&self) -> MutexGuard<'_, Mailbox> {
        self.mailbox.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn change(&self, f: impl FnOnce(&mut Mailbox)) {
        f(&mut self.mailbox());
        self.woken.notify_all();
    }

    /// Whether a report made now is looked at: the last one was taken.
    fn is_awaited(&self) -> bool {
        self.mailbox().taken
    }

    fn is_cancelled(&self) -> bool {
        self.mailbox().cancelled
    }

    /// Lay out the counter's state for the owner, and wake it.
    fn report(&self, state: State, counter: Option<&Counter>) {
        let report = Arc::new(Report {
            state,
            progress: counter.map(Counter::progress).unwrap_or_default(),
            spreads: counter.map(|c| c.spreads().to_vec()).unwrap_or_default(),
            detail: counter.map(Counter::detail),
            worth: counter.map_or(Magnitude::ONE, Counter::worth),
            dropped: counter.map_or(0, Counter::dropped),
        });
        {
            let mut m = self.mailbox();
            m.report = report;
            m.taken = false;
        }
        (self.wake)();
    }

    /// Wait until the store changes or the job is cancelled; with a report `owed`, also until the last one is taken.
    fn wait(&self, owed: bool) {
        let waiting = self.woken.wait_while(self.mailbox(), |m| !(m.changed || m.cancelled || (owed && m.taken)));
        drop(waiting.unwrap_or_else(PoisonError::into_inner));
    }
}

/// Says that the thread broke off, unless it came to an end that it reported.
struct Watch<'a>(&'a Shared);

impl Drop for Watch<'_> {
    fn drop(&mut self) {
        if std::thread::panicking() {
            self.0.report(State::Failed(Error::Broken), None);
        }
    }
}

/// The track a [Job] counts, and what of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    /// The run.
    pub run: RunId,
    /// Its track.
    pub track: TrackId,
    /// What of the track.
    pub what: What,
}

/// A track counted on a thread of its own, up to the end of its run: a run this process writes is followed until it is
/// closed.
///
/// Reports are made as fast as they are taken: the thread copies what it counted only when the owner took the last
/// report, and at every end. The thread keeps the store open. A job dropped is cancelled; the drop does not wait for
/// the thread, which stops after the piece it reads.
pub struct Job {
    shared: Arc<Shared>,
}

impl Job {
    /// Start counting `target` of `store`; `wake` is called when a report is there.
    ///
    /// `resolve` finds the snapshots an item type's bundle refers to, as [Counter::new] takes it. A track that is not
    /// counted as asked is a [State::Failed].
    ///
    /// # Errors
    ///
    /// The thread did not start.
    pub fn start(
        store: Arc<Store>,
        target: Target,
        resolve: impl Fn(&FullVersionOwned) -> Option<&'static ApiBundleOwned> + Send + 'static,
        wake: Wake,
    ) -> Result<Self, Error> {
        let report = Report {
            state: State::Counting,
            progress: Progress::default(),
            spreads: Vec::new(),
            detail: None,
            worth: Magnitude::ONE,
            dropped: 0,
        };
        let shared = Arc::new(Shared {
            mailbox: Mutex::new(Mailbox {
                report: Arc::new(report),
                taken: true,
                cancelled: false,
                changed: false,
            }),
            woken: Condvar::new(),
            wake,
        });
        let of_thread = Arc::clone(&shared);
        std::thread::Builder::new()
            .name("spread".into())
            .spawn(move || {
                let watch = Watch(&of_thread);
                let mut counter = None;
                let state = count(&of_thread, &store, target, &resolve, &mut counter).unwrap_or_else(State::Failed);
                of_thread.report(state, counter.as_ref());
                drop(watch);
            })
            .map_err(Error::Thread)?;
        Ok(Self { shared })
    }

    /// The last report. Taking it asks for the next.
    pub fn report(&self) -> Arc<Report> {
        let mut m = self.shared.mailbox();
        if !core::mem::replace(&mut m.taken, true) {
            self.shared.woken.notify_all();
        }
        Arc::clone(&m.report)
    }

    /// Stop counting after the piece being read; a last report says [State::Cancelled], with what was counted, unless
    /// the count ended before.
    pub fn cancel(&self) {
        self.shared.change(|m| m.cancelled = true);
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        self.cancel();
    }
}

impl core::fmt::Debug for Job {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Job").field("report", &self.shared.mailbox().report).finish_non_exhaustive()
    }
}

/// Count `target` into `counter` until its run ends or the job is cancelled.
fn count(
    shared: &Arc<Shared>,
    store: &Store,
    Target { run, track, what }: Target,
    resolve: ww_self::signature::Resolve<'_, '_>,
    counter: &mut Option<Counter>,
) -> Result<State, Error> {
    let mut changes = store.subscribe();
    let woken = Arc::clone(shared);
    changes.on_change(move || woken.change(|m| m.changed = true));
    let mut held = store.read_run(run)?;
    let late = |counter: &Counter| {
        if counter.is_of_items() {
            store.late(run, track, LateRead::Whole)
        } else {
            Ok(None)
        }
    };
    let counter = counter.insert(Counter::new(held.chain_of(track), track, what, resolve)?);
    // how far the last report of a track being written was
    let mut told = None;
    loop {
        // looked at before the refresh: once the writer is gone, the refresh sees all it wrote. A change after the
        // take raises the flag again
        shared.mailbox().changed = false;
        changes.take();
        let written = store.is_written(run);
        if let Some(e) = store.refresh_held(&mut held).failed {
            return Err(e.into());
        }
        let open = if written { Open::Leave } else { Open::Count };
        loop {
            if shared.is_cancelled() {
                return Ok(State::Cancelled);
            }
            let chain = held.chain_of(track);
            if counter.read_piece(chain, open)?.is_whole() && counter.read_late((chain, run), late(counter)?.as_ref(), open)? {
                break;
            }
            if shared.is_awaited() {
                shared.report(State::Counting, Some(counter));
            }
        }
        if !written {
            return Ok(State::Done);
        }
        // a change elsewhere in the store is none to report; one not looked at yet waits for the last to be taken
        let progress = counter.progress();
        if told != Some(progress) && shared.is_awaited() {
            shared.report(State::Following, Some(counter));
            told = Some(progress);
        }
        shared.wait(told != Some(progress));
    }
}
