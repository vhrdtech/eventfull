//! eventfull's own performance recorded as ordinary tracks: with the setting on, an app hands a [Frame] to
//! [SelfPerf::frame] once a frame, and frame times, store read and parse times, memory and ingest rate go as series,
//! and frames over budget as events ([tracks]), into a run of their own written through the store's API. Shown beside
//! the app's own tracks on the [host] clock, a drop in frame rate or a memory spike lines up with what the data did.
//!
//! Series are sampled and held on a grid of [Settings::sample_period_us]. A frame's values fill the grid points from
//! its start to its end; the points between the frame before and this one hold the values before. A pause longer
//! than [Settings::hold_ms_max] (an app that repaints only on input) starts a new stretch at the next frame: no
//! frames, no samples. Values of frames shorter than a period carry on to the next point filled: times and counts
//! are summed (store time, items), frame times take the longest. One call fills at most [Settings::frame_points_max]
//! points of its frame: the frame's earlier points past that are left out as a gap and counted ([Counts::cut_points]).
//!
//! Time, the resident set and the store's read times come through a [host::Host]: [host::SystemHost] in an app,
//! [host::ManualHost] in a test, so the same frames give the same run bytes.
//!
//! Off ([Settings::enabled] false, the default), [SelfPerf::create] writes nothing and [SelfPerf::frame] does nothing.
//! On and warm, a frame allocates nothing: samples go from a buffer made at the first frame, the hitch payload from a
//! buffer kept, the resident set size through a file kept open; the store allocates when it seals a chunk, at most
//! once every [Settings::flush_ms]. The bench `eventfull_benchmarks selfperf` states the cost per frame.

pub mod host;
mod memory;
pub mod tracks;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use eventfull_core::{ProducerOwned, RunRecordOwned};
use eventfull_store::{
    Counting, EventsWriter, OtherClock, ReadTimes, RunDir, RunOptions, RunWriter, SeriesChain, SeriesWriter, StoreError,
};
use eventfull_time::{ClockError, Tick};
use exact_units::{Magnitude, Ratio64};
use ww_tape::{Element, Sample};

use crate::host::Host;

/// The shortest grid period: at most 100 000 samples a second per track.
pub const SAMPLE_PERIOD_US_MIN: u32 = 10;
/// The longest grid period.
pub const SAMPLE_PERIOD_US_MAX: u32 = 1_000_000;
/// The largest [Settings::hold_ms_max].
pub const HOLD_MS_LIMIT: u32 = 60_000;
/// The largest [Settings::memory_period_ms] and [Settings::flush_ms].
pub const PERIOD_MS_LIMIT: u32 = 60_000;
/// The largest [Settings::frame_points_max].
pub const FRAME_POINTS_LIMIT: u32 = 100_000;
/// Bytes of a hitch's lane name kept; a longer name is cut at a character boundary.
pub const LANE_NAME_BYTES_MAX: usize = 64;
/// Most allocations and reallocations a flush of warm frames makes at the default settings, the store's sealing
/// included: the frames between flushes make none ([Counts::flushes]).
pub const WARM_ALLOCATIONS_MAX: u64 = 600;
/// Most bytes of the run on disk per 60 Hz frame at the default settings.
pub const BYTES_PER_FRAME_MAX: u64 = 1024;
/// Samples pushed at a time while filling: the fill buffer's length per channel.
const FILL_SAMPLES: usize = 256;
/// Nanoseconds per host tick, per microsecond, per millisecond.
const NS_PER_US: i64 = 1_000;
const NS_PER_MS: i64 = 1_000_000;

/// Memory track flag: the host does not tell the resident set size (not Linux); the channel holds 0.
pub const RESIDENT_UNKNOWN: u32 = 1;

/// Hitch flag: the frame's UI pass took longer than the budget.
pub const HITCH_CPU: u32 = 1;
/// Hitch flag: the frame came later than the budget after a frame that asked for the next at once.
pub const HITCH_LATE: u32 = 2;

/// How the recorder records; off by default.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Settings {
    /// Record at all.
    pub enabled: bool,
    /// The series' grid: a sample every this many microseconds, [SAMPLE_PERIOD_US_MIN] to [SAMPLE_PERIOD_US_MAX].
    pub sample_period_us: u32,
    /// A frame whose UI pass, or whose interval after a frame that asked for the next at once, is longer is a hitch.
    pub frame_budget_us: u32,
    /// A pause between frames longer than this starts a new stretch instead of holding the last values: at least a
    /// grid period, at most [HOLD_MS_LIMIT] and [Self::frame_points_max] points.
    pub hold_ms_max: u32,
    /// How often the resident set size is read, at most [PERIOD_MS_LIMIT].
    pub memory_period_ms: u32,
    /// How often the open chunks are sealed into the files, where a reader of the run sees them, at most
    /// [PERIOD_MS_LIMIT].
    pub flush_ms: u32,
    /// Most grid points one frame fills, at least 1, at most [FRAME_POINTS_LIMIT].
    pub frame_points_max: u32,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            enabled: false,
            sample_period_us: 1000,
            frame_budget_us: 16_667,
            hold_ms_max: 1000,
            memory_period_ms: 100,
            flush_ms: 1000,
            frame_points_max: 10_000,
        }
    }
}

impl Settings {
    /// Refused out of their ranges.
    fn check(&self) -> Result<(), SelfPerfError> {
        let refuse = |why| Err(SelfPerfError::Settings(why));
        if !(SAMPLE_PERIOD_US_MIN..=SAMPLE_PERIOD_US_MAX).contains(&self.sample_period_us) {
            return refuse("the sample period is out of its range");
        }
        let hold_points = u64::from(self.hold_ms_max) * 1000 / u64::from(self.sample_period_us);
        if hold_points == 0 {
            return refuse("the longest hold is shorter than a sample period");
        }
        if self.hold_ms_max > HOLD_MS_LIMIT {
            return refuse("the longest hold is above its limit");
        }
        if self.memory_period_ms > PERIOD_MS_LIMIT || self.flush_ms > PERIOD_MS_LIMIT {
            return refuse("the memory or flush period is above its limit");
        }
        if !(1..=FRAME_POINTS_LIMIT).contains(&self.frame_points_max) {
            return refuse("the most points a frame fills is out of its range");
        }
        if hold_points > u64::from(self.frame_points_max) {
            return refuse("the longest hold is more points than a frame fills");
        }
        Ok(())
    }
}

/// Why the recorder stopped or did not start.
#[derive(Debug)]
pub enum SelfPerfError {
    /// The store refused a write.
    Store(StoreError),
    /// The host clock.
    Clock(ClockError),
    /// The store's read times are counted on another clock.
    OtherClock(OtherClock),
    /// A setting out of its range.
    Settings(&'static str),
    /// The run's folder is gone.
    RunRemoved(PathBuf),
}

impl std::fmt::Display for SelfPerfError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SelfPerfError::Store(e) => write!(f, "store: {e}"),
            SelfPerfError::Clock(e) => write!(f, "host clock: {e}"),
            SelfPerfError::OtherClock(e) => e.fmt(f),
            SelfPerfError::Settings(why) => write!(f, "settings: {why}"),
            SelfPerfError::RunRemoved(dir) => write!(f, "the run's folder {} was removed", dir.display()),
        }
    }
}

impl std::error::Error for SelfPerfError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            SelfPerfError::Store(e) => Some(e),
            SelfPerfError::Clock(e) => Some(e),
            SelfPerfError::OtherClock(e) => Some(e),
            SelfPerfError::Settings(_) | SelfPerfError::RunRemoved(_) => None,
        }
    }
}

impl From<StoreError> for SelfPerfError {
    fn from(e: StoreError) -> Self {
        SelfPerfError::Store(e)
    }
}

/// The lane that took longest in a frame: its name and nanoseconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LaneCost<'a> {
    /// The lane's name.
    pub name: &'a str,
    /// Nanoseconds it took.
    pub ns: u64,
}

/// What an app measured of one frame, on the [host] clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Frame<'a> {
    /// When the frame's UI pass started.
    pub start: Tick,
    /// When it ended.
    pub end: Tick,
    /// Whether the frame before asked for this one at once (continuous repaint): only then is a late frame a hitch.
    pub continuous: bool,
    /// Nanoseconds the app's lanes spent in layout (store reads included) within the pass.
    pub layout_ns: u64,
    /// Bytes the app's chunk caches hold now.
    pub caches_bytes: u64,
    /// Bytes the app's group sums hold now.
    pub group_sums_bytes: u64,
    /// Items the app's writers took since the frame before.
    pub ingested_items: u64,
    /// The lane that took longest, when the app times its lanes.
    pub slowest_lane: Option<LaneCost<'a>>,
}

/// A hitch's payload: the frame's times and its slowest lane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hitch<'a> {
    /// The frame's UI pass, ns.
    pub cpu_ns: u64,
    /// From the frame before's start, ns.
    pub interval_ns: u64,
    /// The slowest lane's time, ns; 0 without one.
    pub lane_ns: u64,
    /// The slowest lane's name, cut to [LANE_NAME_BYTES_MAX]; empty without one.
    pub lane: &'a str,
}

/// Bytes of a hitch payload before the lane's name.
const HITCH_HEAD_BYTES: usize = 24;

impl<'a> Hitch<'a> {
    /// The hitch in `payload`; none for bytes that are no hitch.
    pub fn decode(payload: &'a [u8]) -> Option<Hitch<'a>> {
        let (head, lane) = payload.split_at_checked(HITCH_HEAD_BYTES)?;
        let word = |i: usize| head.get(i * 8..i * 8 + 8).and_then(|b| b.try_into().ok()).map(u64::from_le_bytes);
        Some(Hitch {
            cpu_ns: word(0)?,
            interval_ns: word(1)?,
            lane_ns: word(2)?,
            lane: std::str::from_utf8(lane).ok()?,
        })
    }

    /// Writes the hitch into `out`, cleared first; the lane's name cut to [LANE_NAME_BYTES_MAX].
    fn encode(&self, out: &mut Vec<u8>) {
        out.clear();
        for w in [self.cpu_ns, self.interval_ns, self.lane_ns] {
            out.extend_from_slice(&w.to_le_bytes());
        }
        let mut cut = self.lane.len().min(LANE_NAME_BYTES_MAX);
        while !self.lane.is_char_boundary(cut) {
            cut -= 1;
        }
        out.extend_from_slice(self.lane.as_bytes().get(..cut).unwrap_or_default());
    }
}

/// What the recorder counted so far.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counts {
    /// Times the open chunks were sealed into the files: a reader of the run sees more when this moves.
    pub flushes: u64,
    /// Grid points of long frames left out past [Settings::frame_points_max].
    pub cut_points: u64,
    /// Frames left out: one ending before it starts, or starting before the frame before it started (frames handed
    /// in from several threads out of order).
    pub refused_frames: u64,
}

/// The recorder: off, or a run being written.
pub struct SelfPerf {
    rec: Option<Box<Recording>>,
}

impl std::fmt::Debug for SelfPerf {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SelfPerf")
            .field("on", &self.is_on())
            .field("counts", &self.counts())
            .finish_non_exhaustive()
    }
}

/// The recorder's run options: no sync on the frame's thread, no live log, no lineage, a nonce unique to the run.
pub fn run_options() -> RunOptions {
    // a crash may lose what the OS had not written: the run is no capture
    RunOptions {
        live_log: None,
        lineage: None,
        sync: ww_tape::SyncPolicy::None,
        ..RunOptions::live()
    }
}

impl SelfPerf {
    /// A recorder that records nothing.
    pub fn off() -> SelfPerf {
        SelfPerf { rec: None }
    }

    /// A recorder of `settings` writing a run of `producer` under `root` with [run_options], reading `host`; off, it
    /// touches nothing. On, it counts the store's read times ([Host::count_read_times]) until it is closed or dropped.
    pub fn create(root: &Path, producer: ProducerOwned, settings: &Settings, host: Arc<dyn Host>) -> Result<SelfPerf, SelfPerfError> {
        SelfPerf::create_with(root, producer, settings, host, run_options())
    }

    /// As [Self::create], the run written with `options`.
    pub fn create_with(
        root: &Path,
        producer: ProducerOwned,
        settings: &Settings,
        host: Arc<dyn Host>,
        options: RunOptions,
    ) -> Result<SelfPerf, SelfPerfError> {
        if !settings.enabled {
            return Ok(SelfPerf::off());
        }
        settings.check()?;
        let rec = Recording::create(root, producer, settings, host, options)?;
        Ok(SelfPerf { rec: Some(Box::new(rec)) })
    }

    /// Whether it records.
    pub fn is_on(&self) -> bool {
        self.rec.is_some()
    }

    /// The run's folder while it records.
    pub fn run_dir(&self) -> Option<&RunDir> {
        self.rec.as_ref().map(|r| r.run.dir().expect("a folder"))
    }

    /// What it counted so far; zeros when off.
    pub fn counts(&self) -> Counts {
        self.rec.as_ref().map_or_else(Counts::default, |r| r.counts)
    }

    /// Records frame `f`. A frame that ends before it starts, or starts before the frame before it started, is left
    /// out and counted ([Counts::refused_frames]).
    pub fn frame(&mut self, f: &Frame<'_>) -> Result<(), SelfPerfError> {
        match self.rec.as_mut() {
            Some(r) => r.frame(f),
            None => Ok(()),
        }
    }

    /// Seals the open chunks into the files now, as each [Settings::flush_ms] does; nothing when off.
    pub fn flush(&mut self) -> Result<(), SelfPerfError> {
        match self.rec.as_mut() {
            Some(r) => r.flush(),
            None => Ok(()),
        }
    }

    /// Seals what is open, finishes the run and stops recording; nothing when off.
    pub fn close(&mut self) -> Result<(), SelfPerfError> {
        match self.rec.take() {
            Some(r) => r.close(),
            None => Ok(()),
        }
    }
}

/// One series track being written and its fill buffer.
#[derive(Debug)]
struct Series<T> {
    w: SeriesWriter,
    channels: usize,
    /// [FILL_SAMPLES] samples of every channel.
    buf: Vec<T>,
}

impl<T: Sample + Send + Copy + 'static> Series<T> {
    fn new(w: SeriesWriter, channels: usize, zero: T) -> Self {
        Series { w, channels, buf: vec![zero; FILL_SAMPLES * channels] }
    }

    /// Pushes `n` samples of `values`, one per channel, with `flags`.
    fn fill(&mut self, values: &[T], n: u64, flags: u32) -> Result<(), StoreError> {
        debug_assert_eq!(values.len(), self.channels, "a value per channel");
        for frame in self.buf.chunks_exact_mut(self.channels) {
            frame.copy_from_slice(values);
        }
        let mut left = n;
        while left > 0 {
            let k = left.min(FILL_SAMPLES as u64);
            let take = usize::try_from(k).expect("at most FILL_SAMPLES") * self.channels;
            self.w.push_flagged(self.buf.get(..take).expect("the buffer holds FILL_SAMPLES samples"), flags)?;
            left -= k;
        }
        Ok(())
    }
}

/// The four series, made at the first frame.
#[derive(Debug)]
struct SeriesSet {
    frame: Series<f32>,
    store: Series<f32>,
    memory: Series<u64>,
    ingest: Series<f32>,
}

impl SeriesSet {
    fn fill(&mut self, p: &Values, n: u64) -> Result<(), StoreError> {
        let ms = |ns: u64| ns as f32 / NS_PER_MS as f32;
        self.frame.fill(&[ms(p.cpu_ns), ms(p.interval_ns), ms(p.layout_ns), ms(p.record_ns)], n, 0)?;
        self.store.fill(&[ms(p.read_ns), ms(p.parse_ns)], n, 0)?;
        let (resident, flags) = p.resident_bytes.map_or((0, RESIDENT_UNKNOWN), |b| (b, 0));
        self.memory.fill(&[resident, p.caches_bytes, p.group_sums_bytes], n, flags)?;
        let rate = if p.span_ns == 0 {
            0.0
        } else {
            (p.items as f64 * 1e9 / p.span_ns as f64) as f32
        };
        self.ingest.fill(&[rate], n, 0)
    }

    fn gap(&mut self, tick: Tick) -> Result<(), StoreError> {
        self.frame.w.gap(tick)?;
        self.store.w.gap(tick)?;
        self.memory.w.gap(tick)?;
        self.ingest.w.gap(tick)
    }

    fn seal(&mut self) -> Result<(), StoreError> {
        self.frame.w.seal()?;
        self.store.w.seal()?;
        self.memory.w.seal()?;
        self.ingest.w.seal()
    }
}

/// What grid points hold: the values of the frames measured since the last point filled.
#[derive(Debug, Default, Clone, Copy)]
struct Values {
    /// Frames measured into it.
    frames: u32,
    cpu_ns: u64,
    interval_ns: u64,
    layout_ns: u64,
    record_ns: u64,
    read_ns: u64,
    parse_ns: u64,
    /// None where the host does not tell.
    resident_bytes: Option<u64>,
    caches_bytes: u64,
    group_sums_bytes: u64,
    items: u64,
    /// Nanoseconds the items came over.
    span_ns: u64,
}

impl Values {
    /// Empty, the levels (memory) kept.
    fn next(&self) -> Values {
        Values {
            resident_bytes: self.resident_bytes,
            caches_bytes: self.caches_bytes,
            group_sums_bytes: self.group_sums_bytes,
            ..Values::default()
        }
    }
}

/// A run being written.
struct Recording {
    run: RunWriter,
    host: Arc<dyn Host>,
    /// The store's read times counted while it lives.
    _counting: Option<Counting>,
    clock: u32,
    settings: Settings,
    /// Ticks per grid period.
    period_ns: i64,
    series: Option<SeriesSet>,
    hitch: EventsWriter,
    hitch_buf: Vec<u8>,
    /// The current stretch's first grid point and the points filled in it.
    t0: i64,
    filled: u64,
    /// What the last points filled hold, and what the next ones will.
    held: Values,
    pending: Values,
    /// The frame before's start and end, and when the recorder last read memory and sealed.
    last_start: Option<i64>,
    last_end: i64,
    memory_at: Option<i64>,
    flushed_at: i64,
    counts: Counts,
    reads: ReadTimes,
}

impl Recording {
    fn create(
        root: &Path,
        producer: ProducerOwned,
        s: &Settings,
        host: Arc<dyn Host>,
        options: RunOptions,
    ) -> Result<Recording, SelfPerfError> {
        let record = RunRecordOwned {
            producer,
            settings: None,
            inputs: vec![],
            covers: None,
            application: None,
            aliases: Vec::new(),
        };
        let mut run = RunWriter::create(root, &record, options)?;
        let clock = run.add_clock(&host::clock().map_err(SelfPerfError::Clock)?)?;
        assert_eq!(clock, tracks::CLOCK_NUMBER, "a new run numbers its first clock 1: the hitch track's id names it");
        let hitch = run.add_events_track(&tracks::hitch(tracks::HITCH_NUMBER, clock))?;
        let counting = host.count_read_times().map_err(SelfPerfError::OtherClock)?;
        let reads = host.read_times();
        Ok(Recording {
            run,
            host,
            _counting: counting,
            clock,
            settings: *s,
            period_ns: i64::from(s.sample_period_us) * NS_PER_US,
            series: None,
            hitch,
            hitch_buf: Vec::with_capacity(HITCH_HEAD_BYTES + LANE_NAME_BYTES_MAX),
            t0: 0,
            filled: 0,
            held: Values::default(),
            pending: Values::default(),
            last_start: None,
            last_end: 0,
            memory_at: None,
            flushed_at: 0,
            counts: Counts::default(),
            reads,
        })
    }

    /// The four series, their first sample at `first`.
    fn add_series(&mut self, first: Tick) -> Result<SeriesSet, StoreError> {
        let period = Ratio64::new(u64::try_from(self.period_ns).expect("a positive period"), 1).expect("a positive period");
        let ms = Magnitude::pow10(-3);
        let c = self.clock;
        let mut add = |number: u32, label: &str, channels: usize, element: Element, scale: Magnitude| {
            let lanes = u32::try_from(channels).expect("a few channels");
            let def = tracks::series((number, c), label, (lanes, element), period, scale);
            self.run.add_series_track(&def, first, None, SeriesChain::Shared)
        };
        let frame = add(2, tracks::FRAME, tracks::FRAME_CHANNELS.len(), Element::F32, ms)?;
        let store = add(3, tracks::STORE, tracks::STORE_CHANNELS.len(), Element::F32, ms)?;
        let memory = add(4, tracks::MEMORY, tracks::MEMORY_CHANNELS.len(), Element::U64, Magnitude::pow10(0))?;
        let ingest = add(5, tracks::INGEST, tracks::INGEST_CHANNELS.len(), Element::F32, Magnitude::pow10(0))?;
        Ok(SeriesSet {
            frame: Series::new(frame, tracks::FRAME_CHANNELS.len(), 0.0),
            store: Series::new(store, tracks::STORE_CHANNELS.len(), 0.0),
            memory: Series::new(memory, tracks::MEMORY_CHANNELS.len(), 0),
            ingest: Series::new(ingest, tracks::INGEST_CHANNELS.len(), 0.0),
        })
    }

    fn frame(&mut self, f: &Frame<'_>) -> Result<(), SelfPerfError> {
        let began = self.host.now();
        let (start, end) = (f.start.0, f.end.0);
        if end < start || self.last_start.is_some_and(|s| start <= s) {
            self.counts.refused_frames += 1;
            return Ok(());
        }
        let cpu_ns = u64::try_from(end - start).expect("checked above");
        let interval_ns = self.last_start.map_or(0, |s| u64::try_from(start - s).expect("checked above"));
        self.hold_until(start)?;
        self.measure(f, cpu_ns, interval_ns, end);
        let budget_ns = u64::from(self.settings.frame_budget_us) * NS_PER_US as u64;
        let flags = (u32::from(cpu_ns > budget_ns) * HITCH_CPU) | (u32::from(f.continuous && interval_ns > budget_ns) * HITCH_LATE);
        if flags != 0 {
            self.hitch(f, (cpu_ns, interval_ns), flags)?;
        }
        self.fill_until(end)?;
        if end - self.flushed_at >= i64::from(self.settings.flush_ms) * NS_PER_MS {
            self.flush()?;
            self.flushed_at = end;
        }
        self.last_start = Some(start);
        self.last_end = end;
        // the recorder's own time is held by the next points filled
        self.pending.record_ns = u64::try_from(self.host.now().0 - began.0).unwrap_or(0);
        Ok(())
    }

    /// Adds frame `f`'s measures to what the next grid points hold.
    fn measure(&mut self, f: &Frame<'_>, cpu_ns: u64, interval_ns: u64, end: i64) {
        let reads = self.host.read_times();
        let d = reads.since(&self.reads);
        self.reads = reads;
        let p = &mut self.pending;
        p.frames += 1;
        p.cpu_ns = p.cpu_ns.max(cpu_ns);
        p.interval_ns = p.interval_ns.max(interval_ns);
        p.layout_ns = p.layout_ns.max(f.layout_ns);
        p.read_ns += d.read_ns;
        p.parse_ns += d.parse_ns;
        p.caches_bytes = f.caches_bytes;
        p.group_sums_bytes = f.group_sums_bytes;
        p.items += f.ingested_items;
        if self.last_start.is_some() {
            p.span_ns += u64::try_from(end - self.last_end).unwrap_or(0);
        }
        let due = self.memory_at.is_none_or(|at| end - at >= i64::from(self.settings.memory_period_ms) * NS_PER_MS);
        if due {
            p.resident_bytes = self.host.resident_bytes();
            self.memory_at = Some(end);
        }
    }

    /// The series, made at the first frame with their first point at `start`.
    fn series(&mut self, start: i64) -> Result<&mut SeriesSet, StoreError> {
        if self.series.is_none() {
            self.t0 = start;
            self.filled = 0;
            let s = self.add_series(Tick(start))?;
            self.series = Some(s);
        }
        Ok(self.series.as_mut().expect("made above"))
    }

    /// Grid points of the stretch at or before `tick`.
    fn points_to(&self, tick: i64) -> u64 {
        u64::try_from((tick - self.t0).div_euclid(self.period_ns) + 1).unwrap_or(0)
    }

    /// Before a frame starting at `start`: a new stretch from `start` after a pause longer than the longest hold,
    /// else the points before `start` hold the frames measured since the last point, or the last values.
    fn hold_until(&mut self, start: i64) -> Result<(), StoreError> {
        let (period, hold_ns) = (self.period_ns, i64::from(self.settings.hold_ms_max) * NS_PER_MS);
        let (t0, filled) = (self.t0, self.filled);
        let series = self.series(start)?;
        if filled == 0 {
            return Ok(());
        }
        let last_point = t0 + (filled as i64 - 1) * period;
        if start - last_point > hold_ns {
            series.gap(Tick(start))?;
            self.t0 = start;
            self.filled = 0;
            return Ok(());
        }
        let n = self.points_to(start - 1).saturating_sub(self.filled);
        if n > 0 {
            let values = if self.pending.frames > 0 { self.pending } else { self.held };
            self.series.as_mut().expect("made above").fill(&values, n)?;
            self.filled += n;
            if self.pending.frames > 0 {
                self.held = self.pending;
                self.pending = self.pending.next();
            }
        }
        Ok(())
    }

    /// Fills the points up to `end` with what is pending, at most [Settings::frame_points_max] of them: earlier ones
    /// past that are a gap, counted.
    fn fill_until(&mut self, end: i64) -> Result<(), StoreError> {
        let mut n = self.points_to(end).saturating_sub(self.filled);
        let most = u64::from(self.settings.frame_points_max);
        if n > most {
            self.counts.cut_points += n - most;
            let from = self.t0 + i64::try_from(self.points_to(end) - most).expect("points of a stretch fit ticks") * self.period_ns;
            self.series.as_mut().expect("made before the first fill").gap(Tick(from))?;
            self.t0 = from;
            self.filled = 0;
            n = most;
        }
        if n > 0 {
            self.series.as_mut().expect("made before the first fill").fill(&self.pending, n)?;
            self.filled += n;
            self.held = self.pending;
            self.pending = self.pending.next();
        }
        Ok(())
    }

    /// Writes a hitch of frame `f` with `flags`.
    fn hitch(&mut self, f: &Frame<'_>, (cpu_ns, interval_ns): (u64, u64), flags: u32) -> Result<(), StoreError> {
        let lane = f.slowest_lane.unwrap_or(LaneCost { name: "", ns: 0 });
        Hitch { cpu_ns, interval_ns, lane_ns: lane.ns, lane: lane.name }.encode(&mut self.hitch_buf);
        // a late frame's span starts where the frame before started
        let from = match (flags & HITCH_LATE != 0, self.last_start) {
            (true, Some(s)) => s,
            _ => f.start.0,
        };
        self.hitch.push(Tick(from), f.end, flags, &self.hitch_buf)
    }

    /// Seals the open chunks, after checking the run's folder is still there.
    fn flush(&mut self) -> Result<(), SelfPerfError> {
        let dir = self.run.dir().expect("a folder").path();
        // a folder whose check fails is left to the writes, which say why
        if !dir.try_exists().unwrap_or(true) {
            return Err(SelfPerfError::RunRemoved(dir.to_owned()));
        }
        if let Some(s) = self.series.as_mut() {
            s.seal()?;
        }
        self.hitch.seal()?;
        self.counts.flushes += 1;
        Ok(())
    }

    /// Seals what is open and finishes the run, its handles given back first.
    fn close(mut self) -> Result<(), SelfPerfError> {
        self.flush()?;
        let Recording { mut run, series, hitch, .. } = self;
        drop(series);
        drop(hitch);
        run.finish()?;
        Ok(())
    }
}
