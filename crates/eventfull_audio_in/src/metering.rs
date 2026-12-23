//! The readings of an endpoint's stream, shared between the one thread that feeds them and any number of readers.
//!
//! [Metering] is the shared handle; [Metering::wrap] puts a [Metered] stream between a backend and its reader. No
//! reader is ever waited for: each takes the newest readings when it asks, and wakes run with the lock let go.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use crate::listen::Activity;
#[cfg(feature = "serve")]
use crate::meter::Since;
use crate::meter::{ClockReadingOwned, CountersOwned, LEVEL_WINDOW, LevelsOwned, LiveOwned, Meter, PEAK_HOLD};
use crate::refusal::RefusalOwned;
use crate::source::CaptureStream;
use crate::stream::{Captured, StreamInfoOwned};

/// What a [Metering] holds.
#[derive(Debug, Default)]
struct Held {
    meter: Option<Meter>,
    /// Bumped at each change a reader may want.
    version: u64,
    /// The readings at a version, made once however many read them.
    latest: Option<(u64, LiveOwned)>,
    wakers: Vec<Waker>,
    /// What the stream it measures is open for.
    activity: Activity,
    #[cfg(feature = "serve")]
    listeners: Vec<Entry>,
    #[cfg(feature = "serve")]
    last_listener: u32,
}

/// A listener as the metering knows it.
#[cfg(feature = "serve")]
#[derive(Debug)]
struct Entry {
    number: u32,
    since: Since,
    /// Whether its stream ended.
    ended: bool,
    /// The last readings of an ended stream, until it took them.
    last: Option<LiveOwned>,
}

impl Held {
    fn latest(&mut self) -> Option<LiveOwned> {
        if self.latest.as_ref().is_none_or(|(version, _)| *version != self.version) {
            self.latest = self.meter.as_ref().map(|meter| (self.version, meter.live()));
        }
        self.latest.as_ref().map(|(_, live)| live.clone())
    }

    fn wait(&mut self, cx: &Context<'_>) {
        if !self.wakers.iter().any(|waker| waker.will_wake(cx.waker())) {
            self.wakers.push(cx.waker().clone());
        }
    }
}

/// The meter of an endpoint's stream, shared between the stream that feeds it and the readers.
///
/// It keeps the last stream's readings after it ends, until the next opens.
#[derive(Debug, Clone, Default)]
pub struct Metering(Arc<Mutex<Held>>);

impl Metering {
    /// A meter of no stream yet.
    pub fn new() -> Self {
        Self::default()
    }

    fn held(&self) -> MutexGuard<'_, Held> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Changes what is held; the readers wake after the lock is let go.
    fn change(&self, change: impl FnOnce(&mut Held)) {
        let mut held = self.held();
        change(&mut held);
        held.version = held.version.wrapping_add(1);
        let wakers = core::mem::take(&mut held.wakers);
        drop(held);
        wakers.into_iter().for_each(Waker::wake);
    }

    /// Measures `stream` from here on, as a recording's: the readings of an earlier stream go.
    pub fn wrap<S: CaptureStream>(&self, stream: S) -> Metered<S> {
        self.begin(stream.info().clone(), Activity::Recording);
        Metered { stream, metering: self.clone() }
    }

    /// Measures a stream opened as `info` for `activity`: the readings of an earlier stream go.
    pub(crate) fn begin(&self, info: StreamInfoOwned, activity: Activity) {
        let meter = Meter::new(info, LEVEL_WINDOW, PEAK_HOLD);
        self.change(|held| {
            held.meter = Some(meter);
            held.activity = activity;
            #[cfg(feature = "serve")]
            held.listeners.iter_mut().for_each(|listener| listener.since = Since::default());
        });
    }

    pub(crate) fn take(&self, captured: &Captured<'_>) {
        let mut held = self.held();
        let changed = held.meter.as_mut().is_some_and(|meter| meter.take(captured));
        drop(held);
        if changed {
            self.change(|_| {});
        }
    }

    pub(crate) fn set_activity(&self, activity: Activity) {
        self.change(|held| held.activity = activity);
    }

    /// Whether a stream it measures is open, for listeners or a recording.
    pub fn open(&self) -> bool {
        self.activity() != Activity::Closed
    }

    /// What the stream it measures is open for.
    pub fn activity(&self) -> Activity {
        self.held().activity
    }

    /// The levels of the last window; `None` before one ended.
    pub fn levels(&self) -> Option<LevelsOwned> {
        self.held().meter.as_ref().and_then(|meter| meter.levels().cloned())
    }

    /// The counters; `None` before a stream opened.
    pub fn counters(&self) -> Option<CountersOwned> {
        self.held().meter.as_ref().map(|meter| meter.counters().clone())
    }

    /// The clock fit and its history; `None` before a stream opened.
    pub fn clock(&self) -> Option<ClockReadingOwned> {
        self.held().meter.as_ref().map(Meter::clock)
    }

    /// Levels, counters and the clock fit; `None` before a stream opened.
    pub fn live(&self) -> Option<LiveOwned> {
        self.held().latest()
    }

    /// The readings once they changed since `seen`, which it moves on; pending until then.
    pub fn poll_live(&self, seen: &mut u64, cx: &mut Context<'_>) -> Poll<LiveOwned> {
        let mut held = self.held();
        if held.version != *seen
            && let Some(live) = held.latest()
        {
            *seen = held.version;
            return Poll::Ready(live);
        }
        held.wait(cx);
        Poll::Pending
    }

    /// What the stream is open for, once it is not `told`, which it moves on; pending until then.
    pub fn poll_activity(&self, told: &mut Option<Activity>, cx: &mut Context<'_>) -> Poll<Activity> {
        let mut held = self.held();
        if *told != Some(held.activity) {
            *told = Some(held.activity);
            return Poll::Ready(held.activity);
        }
        held.wait(cx);
        Poll::Pending
    }
}

/// The listeners of a served endpoint.
#[cfg(feature = "serve")]
impl Metering {
    /// Adds a listener and gives its number.
    pub(crate) fn join(&self) -> u32 {
        let mut number = 0;
        self.change(|held| {
            held.last_listener = held.last_listener.wrapping_add(1);
            number = held.last_listener;
            let since = held.meter.as_ref().map(Meter::joined).unwrap_or_default();
            held.listeners.push(Entry { number, since, ended: false, last: None });
        });
        number
    }

    pub(crate) fn leave(&self, number: u32) {
        self.held().listeners.retain(|listener| listener.number != number);
    }

    /// Listeners whose stream has not ended.
    pub(crate) fn listeners(&self) -> usize {
        self.held().listeners.iter().filter(|listener| !listener.ended).count()
    }

    /// Starts the held peaks and clipped samples of listener `number` anew; false when there is none.
    pub(crate) fn clear(&self, number: u32) -> bool {
        let mut found = false;
        self.change(|held| {
            let since = held.meter.as_ref().map(Meter::cleared).unwrap_or_default();
            if let Some(listener) = held.listeners.iter_mut().find(|listener| listener.number == number) {
                listener.since = since;
                found = true;
            }
        });
        found
    }

    /// Ends every listener with the readings as they stand.
    pub(crate) fn end_listeners(&self) {
        self.change(|held| {
            let live = held.meter.as_ref().map(Meter::live);
            for listener in held.listeners.iter_mut().filter(|listener| !listener.ended) {
                listener.last = own(held.meter.as_ref(), live.clone(), &listener.since);
                listener.ended = true;
            }
        });
    }

    /// Counts from zero again as a recording joins the stream that runs, or leaves it running for `activity`.
    pub(crate) fn restart(&self, activity: Activity) {
        self.change(|held| {
            if let Some(meter) = held.meter.as_mut() {
                meter.restart();
            }
            held.activity = activity;
        });
    }

    /// The readings of listener `number` as they stand; `None` before a stream opened or once it left.
    pub(crate) fn heard(&self, number: u32) -> Option<LiveOwned> {
        let mut held = self.held();
        let live = held.latest();
        let listener = held.listeners.iter().find(|listener| listener.number == number)?;
        own(held.meter.as_ref(), live, &listener.since)
    }

    /// The readings of listener `number` once they changed since `seen`, which it moves on; after its stream ended the
    /// last ones, then `None`.
    pub(crate) fn poll_heard(&self, number: u32, seen: &mut u64, cx: &mut Context<'_>) -> Poll<Option<LiveOwned>> {
        let mut held = self.held();
        let Some(at) = held.listeners.iter().position(|listener| listener.number == number) else {
            return Poll::Ready(None);
        };
        if let Some(listener) = held.listeners.get_mut(at).filter(|listener| listener.ended) {
            return Poll::Ready(listener.last.take());
        }
        if held.version != *seen {
            let live = held.latest();
            let live = held.listeners.get(at).and_then(|listener| own(held.meter.as_ref(), live, &listener.since));
            if live.is_some() {
                *seen = held.version;
                return Poll::Ready(live);
            }
        }
        held.wait(cx);
        Poll::Pending
    }
}

/// `live` with the held peaks and clipped samples since `since`.
#[cfg(feature = "serve")]
fn own(meter: Option<&Meter>, live: Option<LiveOwned>, since: &Since) -> Option<LiveOwned> {
    let mut live = live?;
    if let (Some(meter), Some(levels)) = (meter, live.levels.as_mut()) {
        meter.since(since, levels);
    }
    Some(live)
}

/// A stream whose blocks and events go through a [Metering] as they are read; nothing else changes.
#[derive(Debug)]
pub struct Metered<S: CaptureStream> {
    stream: S,
    metering: Metering,
}

impl<S: CaptureStream> Metered<S> {
    /// The meter it feeds.
    pub const fn metering(&self) -> &Metering {
        &self.metering
    }
}

impl<S: CaptureStream> CaptureStream for Metered<S> {
    fn info(&self) -> &StreamInfoOwned {
        self.stream.info()
    }

    fn start(&mut self) -> Result<(), RefusalOwned> {
        self.stream.start()
    }

    fn stop(&mut self) -> Result<(), RefusalOwned> {
        self.stream.stop()
    }

    fn next(&mut self, wait: Duration) -> Result<Option<Captured<'_>>, RefusalOwned> {
        let next = self.stream.next(wait)?;
        if let Some(captured) = &next {
            self.metering.take(captured);
        }
        Ok(next)
    }
}

impl<S: CaptureStream> Drop for Metered<S> {
    fn drop(&mut self) {
        self.metering.set_activity(Activity::Closed);
    }
}
