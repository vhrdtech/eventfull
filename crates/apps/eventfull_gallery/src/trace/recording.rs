//! The trace as logweaver's writer records it: the process's marks, drained on a thread of their own into a run of a
//! store in memory.
//!
//! The drain's thread leaves no marks, and neither do the panel over the store and the store itself: the trace never traces itself.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use egui::Context;
use eventfull_store::{CloseAs, Marks, MemoryBound, ProjectOptions, RunOptions, Store, StoreOptions};
use eventfull_time::Tick;
use eventfull_timeline::trace_panel::{Trace, TracePanel};
use eventfull_view::decode::Decoders;
use exact_units::Millis;
use logweaver::sample::SystemProbe;
use logweaver::{StoreRun, Writer, host_clock_key, host_tick};
use logweaver_marks::{
    BoostChange, Callsite, CallsiteId, DRAIN_EVERY, Draining, Filter, FilterChange, Level, OverBudget, Records, Sink, ThreadEnded,
    ThreadInfo,
};

use crate::Settings;
use crate::gallery::{held_text, own_project, own_record};

/// Whether this build can trace.
pub(super) const AVAILABLE: bool = true;

/// How long a mark waits at most before the panel sees it: each seal is a chunk per lane and a frame of the window.
const SEAL_EVERY: Millis<u64> = Millis::new(250);
/// The lanes' thread for one without a name, as the writer names it.
const UNNAMED: &str = logweaver::tracks::SHARED;

/// What the drain's thread tells of the writer.
#[derive(Debug, Default)]
struct Told {
    /// Records the writer took but could not write.
    lost: AtomicU64,
    failure: Mutex<Option<String>>,
}

/// The writer as the drain's sink, telling how it fares after each drain.
struct Watched {
    writer: Writer<StoreRun>,
    told: Arc<Told>,
}

impl Sink for Watched {
    fn callsite(&mut self, id: CallsiteId, callsite: &'static Callsite) {
        self.writer.callsite(id, callsite);
    }

    fn records(&mut self, thread: ThreadInfo<'_>, records: Records<'_>) {
        self.writer.records(thread, records);
    }

    fn ended(&mut self, thread: ThreadEnded) {
        self.writer.ended(thread);
    }

    fn gauge(&mut self, at: exact_units::Nanos<u64>, name: &'static str, value: i64) {
        self.writer.gauge(at, name, value);
    }

    fn drained(&mut self) {
        self.writer.drained();
        self.told.lost.store(self.writer.lost().get(), Ordering::Relaxed);
        if let Some(e) = self.writer.take_failure() {
            let mut failure = self.told.failure.lock().unwrap_or_else(PoisonError::into_inner);
            failure.get_or_insert_with(|| causes(&e));
        }
    }

    fn filter(&mut self, change: &FilterChange) {
        self.writer.filter(change);
    }

    fn over_budget(&mut self, loss: OverBudget) {
        self.writer.over_budget(loss);
    }

    fn boost(&mut self, change: &BoostChange) {
        self.writer.boost(change);
    }
}

/// `e` with what caused it, in one line.
fn causes(e: &dyn std::error::Error) -> String {
    let mut text = e.to_string();
    let mut cause = e.source();
    while let Some(e) = cause {
        text = format!("{text}: {e}");
        cause = e.source();
    }
    text
}

/// The process's trace while it is recorded.
pub(super) struct Recording {
    store: Arc<Store>,
    bound: MemoryBound,
    draining: Draining<Watched>,
    told: Arc<Told>,
    /// The filter in force before, put back at the end.
    filter: Filter,
    /// Marks the process had dropped before the trace.
    dropped_before: u64,
}

impl Recording {
    /// Starts a trace of every mark of the process, bounded as `settings` say, and the panel that shows it.
    ///
    /// The calling thread is the one that draws the gallery's frames.
    pub(super) fn start(settings: &Settings, ctx: &Context) -> Result<(Self, TracePanel), String> {
        let bound = settings.trace_bound()?;
        // the trace's own writes and reads are no part of what it shows
        let project = ProjectOptions { marks: Marks::Off, ..own_project() };
        let store = Arc::new(Store::memory(StoreOptions::new(project), bound).map_err(|e| causes(&e))?);
        let started = host_tick();
        let writing = logweaver::Settings { seal_every: SEAL_EVERY, ..logweaver::Settings::default() };
        let options = RunOptions { lineage: None, ..RunOptions::live() };
        let writer = Writer::in_store(Arc::clone(&store), &own_record(), options, writing)
            .and_then(|w| w.sample(SystemProbe::new()))
            .map_err(|e| causes(&e))?;
        let trace = Trace {
            run: writer.run().id(),
            clock: host_clock_key(),
            started,
            wall_zero: wall_zero(started),
            frame_thread: std::thread::current().name().unwrap_or(UNNAMED).to_owned(),
        };
        let mut decoders = Decoders::default();
        logweaver_decoder::register_with_own_run(&mut decoders, trace.run);
        let panel = TracePanel::new(Arc::clone(&store), trace, Arc::new(decoders), ctx).map_err(|e| causes(&e))?;
        let told = Arc::new(Told::default());
        let draining = Draining::start(Watched { writer, told: Arc::clone(&told) }, DRAIN_EVERY).map_err(|e| causes(&e))?;
        let filter = logweaver_marks::filter();
        logweaver_marks::set_filter(Filter::up_to(Level::Trace));
        let dropped_before = logweaver_marks::counts().dropped.get();
        let recording = Self { store, bound, draining, told, filter, dropped_before };
        Ok((recording, panel))
    }

    /// The first error the writer met.
    pub(super) fn failure(&self) -> Option<String> {
        self.told.failure.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// "held 3.1 of 64 MiB, 0.0 MiB dropped, 0 marks lost".
    pub(super) fn status(&self) -> String {
        let held = match self.store.memory_held() {
            Some(Ok(held)) => held_text(&held, self.bound),
            None => "held nothing in memory".to_owned(),
            Some(Err(e)) => format!("held: {e}"),
        };
        let dropped = logweaver_marks::counts().dropped.get().saturating_sub(self.dropped_before);
        let lost = dropped.saturating_add(self.told.lost.load(Ordering::Relaxed));
        format!("{held}, {lost} marks lost")
    }

    /// The tick of the trace's clock now.
    #[expect(clippy::unused_self, reason = "without the feature this is asked of a Recording that never exists")]
    pub(super) fn now(&self) -> Tick {
        host_tick()
    }

    /// Puts the filter back, drains the last marks and closes the run.
    pub(super) fn stop(self) -> Result<(), String> {
        logweaver_marks::set_filter(self.filter);
        let watched = self.draining.stop().map_err(|panic| {
            let said = panic.downcast_ref::<String>().map(String::as_str);
            let said = said.or_else(|| panic.downcast_ref::<&str>().copied());
            format!("the trace's drain panicked: {}", said.unwrap_or("without a message"))
        })?;
        let mut run = watched.writer.finish().map_err(|e| causes(&e))?;
        run.close(CloseAs::Closed).map(drop).map_err(|e| causes(&e))
    }
}

/// The UTC of the host clock's tick 0 in nanoseconds since the Unix epoch, `now` its tick now; None with the system's
/// clock set before 1970 or past the year 2262.
fn wall_zero(now: Tick) -> Option<Tick> {
    let utc = SystemTime::now().duration_since(UNIX_EPOCH).ok()?;
    let utc = i64::try_from(utc.as_nanos()).ok()?;
    utc.checked_sub(now.0).map(Tick)
}
