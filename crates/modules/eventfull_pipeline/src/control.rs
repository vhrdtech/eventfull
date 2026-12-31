//! What an app does with a job at work, and sees of it.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use eventfull_pipeline_api::{PipelineInfoOwned, StatusOwned, Switched};
use eventfull_time::Tick;
use exact_units::{Micros, Permille};

use crate::{Error, Port, Result};

/// The time since a moment of the caller's choice. The kit reads no clock of its own: a browser has another one than a PC.
pub trait Now: Send + Sync + 'static {
    /// The time now. It never goes back.
    fn now(&self) -> Duration;

    /// The time of day since 1970 (UTC), for a source. None where the caller has none.
    fn utc(&self) -> Option<Duration> {
        None
    }
}

impl<F: Fn() -> Duration + Send + Sync + 'static> Now for F {
    fn now(&self) -> Duration {
        self()
    }
}

/// Stops and switches a job at work, and tells how it goes. Each clone is a handle on the same job.
#[derive(Clone)]
pub struct Control(Arc<Shared>);

struct Shared {
    now: Box<dyn Now>,
    /// Beside the lock: a long batch asks for it often
    stopped: AtomicBool,
    state: Mutex<State>,
}

struct State {
    /// For each output: whether it can be off, and whether it is on
    outputs: Vec<(bool, bool)>,
    /// How often one was switched
    switched: u64,
    status: StatusOwned,
    /// The outputs are complete up to here
    until: Option<Tick>,
    working_since: Option<Duration>,
    /// The time that went into batches
    busy: Duration,
    /// When the status was read last, and the busy time then
    read: (Duration, Duration),
}

impl Control {
    pub(crate) fn new(info: &PipelineInfoOwned, on: &[bool], now: impl Now) -> Self {
        let start = now.now();
        let outputs = info.outputs.iter().zip(on).map(|(output, on)| (output.optional, *on)).collect();
        Self(Arc::new(Shared {
            now: Box::new(now),
            stopped: AtomicBool::new(false),
            state: Mutex::new(State {
                outputs,
                switched: 0,
                status: StatusOwned::idle(),
                until: None,
                working_since: None,
                busy: Duration::ZERO,
                read: (start, Duration::ZERO),
            }),
        }))
    }

    /// Ends the job at the next batch, or within one that asks [Outputs::stopped](crate::Outputs::stopped). What was put
    /// out is kept.
    pub fn stop(&self) {
        self.0.stopped.store(true, Ordering::Relaxed);
    }

    /// Whether the job was told to stop.
    pub fn is_stopped(&self) -> bool {
        self.0.stopped.load(Ordering::Relaxed)
    }

    /// Switches an optional output from the next batch on.
    ///
    /// # Errors
    ///
    /// There is no such output, or it can't be off.
    pub fn switch(&self, output: Port, on: bool) -> Result<Switched> {
        let mut state = self.lock();
        match state.outputs.get_mut(output.index()) {
            Some((optional, is)) if *optional || on => *is = on,
            _ => return Err(Error::Output(output.0)),
        }
        state.switched = state.switched.saturating_add(1);
        Ok(Switched { from: state.until })
    }

    /// How the job goes. One caller asks: the share of time is that since it asked last.
    pub fn status(&self) -> StatusOwned {
        let now = self.0.now.now();
        let mut state = self.lock();
        let working = state.working_since.map(|since| now.saturating_sub(since));
        let busy = state.busy.saturating_add(working.unwrap_or_default());
        let (read, busy_then) = std::mem::replace(&mut state.read, (now, busy));
        let (passed, busy) = (now.saturating_sub(read).as_micros(), busy.saturating_sub(busy_then).as_micros());
        let share = busy.saturating_mul(1000).checked_div(passed).unwrap_or(0).min(1000);
        StatusOwned {
            busy: Permille::new(u16::try_from(share).unwrap_or(1000)),
            working: working.map(|time| Micros::new(u64::try_from(time.as_micros()).unwrap_or(u64::MAX))),
            ..state.status.clone()
        }
    }

    /// The switches, when they changed since `seen` of them were seen.
    pub(crate) fn switches(&self, seen: &mut u64) -> Option<Vec<bool>> {
        let state = self.lock();
        let changed = state.switched != *seen;
        *seen = state.switched;
        changed.then(|| state.outputs.iter().map(|(_, on)| *on).collect())
    }

    /// The time now.
    pub(crate) fn now(&self) -> Duration {
        self.0.now.now()
    }

    /// The time of day.
    pub(crate) fn utc(&self) -> Option<Duration> {
        self.0.now.utc()
    }

    /// Runs `work` as one batch.
    pub(crate) fn batch<T>(&self, work: impl FnOnce() -> T) -> T {
        let since = self.0.now.now();
        self.lock().working_since = Some(since);
        let result = work();
        let took = self.0.now.now().saturating_sub(since);
        let mut state = self.lock();
        state.working_since = None;
        state.busy = state.busy.saturating_add(took);
        result
    }

    pub(crate) fn tell(&self, until: Option<Tick>, change: impl FnOnce(&mut StatusOwned)) {
        let mut state = self.lock();
        state.until = state.until.max(until);
        change(&mut state.status);
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        // no code of an author runs under this lock, so the state is whole
        self.0.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl std::fmt::Debug for Control {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Control").field("stopped", &self.is_stopped()).finish_non_exhaustive()
    }
}
