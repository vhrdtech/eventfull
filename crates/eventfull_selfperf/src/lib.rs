//! eventfull's own performance recorded as ordinary tracks: an app lends the recorder a run ([SelfPerf::attach]), and
//! the recorder declares its clock and tracks there ([tracks]) with the store's regular calls and pushes through their
//! handles. Each frame the app hands a [Frame] to [SelfPerf::frame]: frame times, store read and parse times, memory
//! and ingest rate go as series, frames over budget as events. Shown beside the app's own tracks on the [host] clock,
//! a drop in frame rate or a memory spike lines up with what the data did.
//!
//! The recorder writes nothing of its own: the run, where it lives (in memory with a bound, in a folder) and when it
//! ends are the app's. [SelfPerf::close] seals its tracks and gives the handles back; the app finishes the run.
//!
//! Series are sampled and held on a grid of [Settings::sample_period]. A frame's values fill the grid points from
//! its start to its end; the points between the frame before and this one hold the values before. A pause longer
//! than [Settings::hold_max] (an app that repaints only on input) starts a new stretch at the next frame: no
//! frames, no samples. Values of frames shorter than a period carry on to the next point filled: times and counts
//! are summed (store time, items), frame times take the longest. One call fills at most [Settings::frame_points_max]
//! points of its frame: the frame's earlier points past that are left out as a gap and counted ([Counts::cut_points]).
//!
//! Time, the resident set and the store's read times come through a [host::Host]: [host::SystemHost] in an app,
//! [host::ManualHost] in a test, so the same frames give the same run bytes.
//!
//! Off ([SelfPerf::off], no run lent), it declares nothing and counts nothing, and [SelfPerf::frame] returns at once.
//! On and warm, a frame allocates nothing: samples go from buffers made at the attach, the hitch payload from a buffer
//! kept, the resident set size through a file kept open; the store allocates when it seals a chunk, at most once every
//! [Settings::flush_period]. The bench `eventfull_benchmarks selfperf` states the cost per frame.

pub mod host;
mod memory;
pub mod tracks;

use std::sync::Arc;

use eventfull_core::TrackId;
use eventfull_store::{Counting, EventsWriter, OtherClock, ReadTimes, RunWriter, SeriesChain, SeriesWriter, StoreError};
use eventfull_time::{ClockError, Tick, Ticks};
use exact_units::{Magnitude, Micros, Millis, Nanos, Ratio64};
use ww_tape::{Element, Sample};

use crate::host::Host;

/// The shortest grid period: at most 100 000 samples a second per track.
pub const SAMPLE_PERIOD_MIN: Micros<u32> = Micros::new(10);
/// The longest grid period.
pub const SAMPLE_PERIOD_MAX: Micros<u32> = Micros::new(1_000_000);
/// The largest [Settings::hold_max].
pub const HOLD_MAX: Millis<u32> = Millis::new(60_000);
/// The largest [Settings::memory_period] and [Settings::flush_period].
pub const PERIOD_MAX: Millis<u32> = Millis::new(60_000);
/// The largest [Settings::frame_points_max].
pub const FRAME_POINTS_MAX: u32 = 100_000;
/// Bytes of a hitch's lane name kept; a longer name is cut at a character boundary.
pub const LANE_NAME_BYTES_MAX: usize = 64;
/// Most allocations and reallocations a flush of warm frames makes at the default settings, the store's sealing
/// included: the frames between flushes make none ([Counts::flushes]).
pub const WARM_ALLOCATIONS_MAX: u64 = 600;
/// Most bytes the recorder adds to the run per 60 Hz frame at the default settings.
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

/// How the recorder records.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Settings {
    /// The series' grid: a sample every this long, [SAMPLE_PERIOD_MIN] to [SAMPLE_PERIOD_MAX].
    pub sample_period: Micros<u32>,
    /// A frame whose UI pass, or whose interval after a frame that asked for the next at once, is longer is a hitch.
    pub frame_budget: Micros<u32>,
    /// A pause between frames longer than this starts a new stretch instead of holding the last values: at least a
    /// grid period, at most [HOLD_MAX] and [Self::frame_points_max] points.
    pub hold_max: Millis<u32>,
    /// How often the resident set size is read, at most [PERIOD_MAX].
    pub memory_period: Millis<u32>,
    /// How often the open chunks are sealed into the run, where its readers see them, at most [PERIOD_MAX].
    pub flush_period: Millis<u32>,
    /// Most grid points one frame fills, at least 1, at most [FRAME_POINTS_MAX].
    pub frame_points_max: u32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            sample_period: Micros::new(1000),
            frame_budget: Micros::new(16_667),
            hold_max: Millis::new(1000),
            memory_period: Millis::new(100),
            flush_period: Millis::new(1000),
            frame_points_max: 10_000,
        }
    }
}

impl Settings {
    /// Refused out of their ranges.
    fn check(&self) -> Result<(), SelfPerfError> {
        let refuse = |why| Err(SelfPerfError::Settings(why));
        if !(SAMPLE_PERIOD_MIN..=SAMPLE_PERIOD_MAX).contains(&self.sample_period) {
            return refuse("the sample period is out of its range");
        }
        let hold_points = u64::from(self.hold_max.get()) * 1000 / u64::from(self.sample_period.get());
        if hold_points == 0 {
            return refuse("the longest hold is shorter than a sample period");
        }
        if self.hold_max > HOLD_MAX {
            return refuse("the longest hold is above its limit");
        }
        if self.memory_period > PERIOD_MAX || self.flush_period > PERIOD_MAX {
            return refuse("the memory or flush period is above its limit");
        }
        if !(1..=FRAME_POINTS_MAX).contains(&self.frame_points_max) {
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
    /// The store refused a declaration or a write.
    Store(StoreError),
    /// The host clock.
    Clock(ClockError),
    /// The store's read times are counted on another clock.
    OtherClock(OtherClock),
    /// A setting out of its range.
    Settings(&'static str),
}

impl std::fmt::Display for SelfPerfError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Store(e) => write!(f, "store: {e}"),
            Self::Clock(e) => write!(f, "host clock: {e}"),
            Self::OtherClock(e) => e.fmt(f),
            Self::Settings(why) => write!(f, "settings: {why}"),
        }
    }
}

impl std::error::Error for SelfPerfError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Store(e) => Some(e),
            Self::Clock(e) => Some(e),
            Self::OtherClock(e) => Some(e),
            Self::Settings(_) => None,
        }
    }
}

impl From<StoreError> for SelfPerfError {
    fn from(e: StoreError) -> Self {
        Self::Store(e)
    }
}

/// The lane that took longest in a frame: its name and time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LaneCost<'a> {
    /// The lane's name.
    pub name: &'a str,
    /// The time it took.
    pub time: Nanos<u64>,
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
    /// The time the app's lanes spent in layout (store reads included) within the pass.
    pub layout: Nanos<u64>,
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
    /// The frame's UI pass.
    pub cpu: Nanos<u64>,
    /// From the frame before's start.
    pub interval: Nanos<u64>,
    /// The slowest lane's time; 0 without one.
    pub lane_time: Nanos<u64>,
    /// The slowest lane's name, cut to [LANE_NAME_BYTES_MAX]; empty without one.
    pub lane: &'a str,
}

/// Bytes of a hitch payload before the lane's name.
const HITCH_HEAD_BYTES: usize = 24;

impl<'a> Hitch<'a> {
    /// The hitch in `payload`; none for bytes that are no hitch.
    pub fn decode(payload: &'a [u8]) -> Option<Self> {
        let (head, lane) = payload.split_at_checked(HITCH_HEAD_BYTES)?;
        let word = |i: usize| head.get(i * 8..i * 8 + 8).and_then(|b| b.try_into().ok()).map(u64::from_le_bytes);
        Some(Hitch {
            cpu: Nanos::new(word(0)?),
            interval: Nanos::new(word(1)?),
            lane_time: Nanos::new(word(2)?),
            lane: std::str::from_utf8(lane).ok()?,
        })
    }

    /// Writes the hitch into `out`, cleared first; the lane's name cut to [LANE_NAME_BYTES_MAX].
    fn encode(&self, out: &mut Vec<u8>) {
        out.clear();
        for w in [self.cpu.get(), self.interval.get(), self.lane_time.get()] {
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
    /// Times the open chunks were sealed into the run: a reader of the run sees more when this moves.
    pub flushes: u64,
    /// Grid points pushed to each series track.
    pub points: u64,
    /// Hitches pushed.
    pub hitches: u64,
    /// Grid points of long frames left out past [Settings::frame_points_max].
    pub cut_points: u64,
    /// Frames left out: one ending before it starts, or starting before the frame before it started (frames handed
    /// in from several threads out of order).
    pub refused_frames: u64,
    /// Writes the store refused. The recorder stops at the first: its tracks' stretches would no longer line up.
    pub refused_writes: u64,
}

/// The recorder's clock and tracks in the run it was lent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tracks {
    /// The host clock's number in the run.
    pub clock: u32,
    /// [tracks::HITCH].
    pub hitch: TrackId,
    /// [tracks::FRAME].
    pub frame: TrackId,
    /// [tracks::STORE].
    pub store: TrackId,
    /// [tracks::MEMORY].
    pub memory: TrackId,
    /// [tracks::INGEST].
    pub ingest: TrackId,
}

impl Tracks {
    /// The four series, in [tracks::SERIES] order.
    pub fn series(&self) -> [TrackId; 4] {
        [self.frame, self.store, self.memory, self.ingest]
    }
}

/// The recorder: off, or recording into a run it was lent.
pub struct SelfPerf {
    rec: Option<Box<Recording>>,
    tracks: Option<Tracks>,
    counts: Counts,
}

impl std::fmt::Debug for SelfPerf {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SelfPerf")
            .field("on", &self.is_on())
            .field("tracks", &self.tracks)
            .field("counts", &self.counts)
            .finish_non_exhaustive()
    }
}

impl Default for SelfPerf {
    fn default() -> Self {
        Self::off()
    }
}

impl SelfPerf {
    /// A recorder with no run: it declares nothing, counts nothing, and each call returns at once.
    pub fn off() -> Self {
        Self { rec: None, tracks: None, counts: Counts::default() }
    }

    /// A recorder of `settings` pushing into `run`, reading `host`. It takes the run's host clock, or adds it, and
    /// adds its five tracks from the run's next free track number ([RunWriter::next_track_number]), all in the
    /// shared chain; it keeps only their handles. It counts the store's read times ([Host::count_read_times]) until
    /// it is closed or dropped.
    ///
    /// # Errors
    ///
    /// [SelfPerfError::Settings] out of their ranges, [SelfPerfError::Store] where the run refuses a clock or a
    /// track (tracks added before the refusal stay in the run, without samples).
    pub fn attach(run: &mut RunWriter, settings: &Settings, host: Arc<dyn Host>) -> Result<Self, SelfPerfError> {
        settings.check()?;
        let (rec, tracks) = Recording::attach(run, settings, host)?;
        Ok(Self {
            rec: Some(Box::new(rec)),
            tracks: Some(tracks),
            counts: Counts::default(),
        })
    }

    /// Whether it records: attached, and not stopped by a refused write or [Self::close].
    pub fn is_on(&self) -> bool {
        self.rec.is_some()
    }

    /// Its clock and tracks in the run, from the attach on, also once stopped; none when off.
    pub fn tracks(&self) -> Option<Tracks> {
        self.tracks
    }

    /// What it counted so far; zeros when off.
    pub fn counts(&self) -> Counts {
        self.counts
    }

    /// Records frame `f`. A frame that ends before it starts, or starts before the frame before it started, is left
    /// out and counted ([Counts::refused_frames]).
    ///
    /// # Errors
    ///
    /// [SelfPerfError::Store] for a write the store refused: counted ([Counts::refused_writes]), and the recorder
    /// stops, its handles given back to the run.
    pub fn frame(&mut self, f: &Frame<'_>) -> Result<(), SelfPerfError> {
        let Some(r) = self.rec.as_mut() else { return Ok(()) };
        let done = r.frame(f, &mut self.counts);
        self.stop_on_error(done)
    }

    /// Seals the open chunks into the run now, as each [Settings::flush_period] does; nothing when off. Errors as
    /// [Self::frame].
    pub fn flush(&mut self) -> Result<(), SelfPerfError> {
        let Some(r) = self.rec.as_mut() else { return Ok(()) };
        let done = r.flush(&mut self.counts);
        self.stop_on_error(done)
    }

    /// Seals what is open and stops recording, its handles given back to the run; the run is the app's to finish.
    /// Nothing when off. Errors as [Self::frame].
    pub fn close(&mut self) -> Result<(), SelfPerfError> {
        let Some(mut r) = self.rec.take() else { return Ok(()) };
        let done = r.flush(&mut self.counts);
        drop(r);
        self.stop_on_error(done)
    }

    fn stop_on_error(&mut self, done: Result<(), StoreError>) -> Result<(), SelfPerfError> {
        done.map_err(|e| {
            self.counts.refused_writes += 1;
            self.rec = None;
            SelfPerfError::Store(e)
        })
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

impl<T: Sample + Send + Sync + Copy + 'static> Series<T> {
    fn new(w: SeriesWriter, channels: usize, zero: T) -> Self {
        Self { w, channels, buf: vec![zero; FILL_SAMPLES * channels] }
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

/// The four series.
#[derive(Debug)]
struct SeriesSet {
    frame: Series<f32>,
    store: Series<f32>,
    memory: Series<u64>,
    ingest: Series<f32>,
}

impl SeriesSet {
    /// Adds the four series to `run` on clock `clock` from track number `first_number`, their first sample at
    /// `first`, a sample each `period`.
    fn add(run: &mut RunWriter, clock: u32, first_number: u32, period: Ticks, first: Tick) -> Result<Self, StoreError> {
        let period = Ratio64::new(u64::try_from(period.0).expect("a positive period"), 1).expect("a positive period");
        let ms = Magnitude::pow10(-3);
        let mut k = 0;
        let mut add = |label: &str, channels: usize, element: Element, scale: Magnitude| {
            let number = first_number.checked_add(k).ok_or(StoreError::Refused(eventfull_store::Refused::TooMany))?;
            k += 1;
            let lanes = u32::try_from(channels).expect("a few channels");
            let def = tracks::series((number, clock), label, (lanes, element), period, scale);
            run.add_series_track(&def, first, None, SeriesChain::Shared)
        };
        let frame = add(tracks::FRAME, tracks::FRAME_CHANNELS.len(), Element::F32, ms)?;
        let store = add(tracks::STORE, tracks::STORE_CHANNELS.len(), Element::F32, ms)?;
        let memory = add(tracks::MEMORY, tracks::MEMORY_CHANNELS.len(), Element::U64, Magnitude::pow10(0))?;
        let ingest = add(tracks::INGEST, tracks::INGEST_CHANNELS.len(), Element::F32, Magnitude::pow10(0))?;
        Ok(Self {
            frame: Series::new(frame, tracks::FRAME_CHANNELS.len(), 0.0),
            store: Series::new(store, tracks::STORE_CHANNELS.len(), 0.0),
            memory: Series::new(memory, tracks::MEMORY_CHANNELS.len(), 0),
            ingest: Series::new(ingest, tracks::INGEST_CHANNELS.len(), 0.0),
        })
    }

    fn fill(&mut self, p: &Values, n: u64) -> Result<(), StoreError> {
        let ms = |t: Nanos<u64>| t.get() as f32 / NS_PER_MS as f32;
        self.frame.fill(&[ms(p.cpu), ms(p.interval), ms(p.layout), ms(p.record)], n, 0)?;
        self.store.fill(&[ms(p.read), ms(p.parse)], n, 0)?;
        let (resident, flags) = p.resident_bytes.map_or((0, RESIDENT_UNKNOWN), |b| (b, 0));
        self.memory.fill(&[resident, p.caches_bytes, p.group_sums_bytes], n, flags)?;
        let rate = if p.span.get() == 0 {
            0.0
        } else {
            (p.items as f64 * 1e9 / p.span.get() as f64) as f32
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
    cpu: Nanos<u64>,
    interval: Nanos<u64>,
    layout: Nanos<u64>,
    record: Nanos<u64>,
    read: Nanos<u64>,
    parse: Nanos<u64>,
    /// None where the host does not tell.
    resident_bytes: Option<u64>,
    caches_bytes: u64,
    group_sums_bytes: u64,
    items: u64,
    /// The time the items came over.
    span: Nanos<u64>,
}

impl Values {
    /// Empty, the levels (memory) kept.
    fn next(&self) -> Self {
        Self {
            resident_bytes: self.resident_bytes,
            caches_bytes: self.caches_bytes,
            group_sums_bytes: self.group_sums_bytes,
            ..Self::default()
        }
    }
}

/// The handles of the tracks being written and what the next grid points hold.
struct Recording {
    host: Arc<dyn Host>,
    /// The store's read times counted while it lives.
    _counting: Option<Counting>,
    settings: Settings,
    /// Ticks per grid period.
    period: Ticks,
    series: SeriesSet,
    hitch: EventsWriter,
    hitch_buf: Vec<u8>,
    /// Whether a frame came: the first moves the series' first tick to its start.
    started: bool,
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
    reads: ReadTimes,
}

impl Recording {
    /// The clock and tracks declared in `run`, their handles kept.
    fn attach(run: &mut RunWriter, s: &Settings, host: Arc<dyn Host>) -> Result<(Self, Tracks), SelfPerfError> {
        let clock_def = host::clock().map_err(SelfPerfError::Clock)?;
        let clock = match run.clock_number(&clock_def) {
            Some(n) => n,
            None => run.add_clock(&clock_def)?,
        };
        let number = run.next_track_number()?;
        let hitch = run.add_events_track(&tracks::hitch(number, clock))?;
        let period = Ticks(i64::from(s.sample_period.get()) * NS_PER_US);
        let series_from = number.checked_add(1).ok_or(StoreError::Refused(eventfull_store::Refused::TooMany))?;
        // the first frame's start replaces this tick before any sample
        let series = SeriesSet::add(run, clock, series_from, period, host.now())?;
        let tracks = Tracks {
            clock,
            hitch: hitch.id(),
            frame: series.frame.w.id(),
            store: series.store.w.id(),
            memory: series.memory.w.id(),
            ingest: series.ingest.w.id(),
        };
        let counting = host.count_read_times().map_err(SelfPerfError::OtherClock)?;
        let reads = host.read_times();
        let rec = Self {
            host,
            _counting: counting,
            settings: *s,
            period,
            series,
            hitch,
            hitch_buf: Vec::with_capacity(HITCH_HEAD_BYTES + LANE_NAME_BYTES_MAX),
            started: false,
            t0: 0,
            filled: 0,
            held: Values::default(),
            pending: Values::default(),
            last_start: None,
            last_end: 0,
            memory_at: None,
            flushed_at: 0,
            reads,
        };
        Ok((rec, tracks))
    }

    fn frame(&mut self, f: &Frame<'_>, counts: &mut Counts) -> Result<(), StoreError> {
        let began = self.host.now();
        let (start, end) = (f.start.0, f.end.0);
        if end < start || self.last_start.is_some_and(|s| start <= s) {
            counts.refused_frames += 1;
            return Ok(());
        }
        let cpu = Nanos::new(u64::try_from(end - start).expect("checked above"));
        let interval = Nanos::new(self.last_start.map_or(0, |s| u64::try_from(start - s).expect("checked above")));
        self.hold_until(start, counts)?;
        self.measure(f, cpu, interval, end);
        let budget = Nanos::new(u64::from(self.settings.frame_budget.get()) * NS_PER_US as u64);
        let flags = (u32::from(cpu > budget) * HITCH_CPU) | (u32::from(f.continuous && interval > budget) * HITCH_LATE);
        if flags != 0 {
            self.hitch(f, (cpu, interval), flags)?;
            counts.hitches += 1;
        }
        self.fill_until(end, counts)?;
        if end - self.flushed_at >= i64::from(self.settings.flush_period.get()) * NS_PER_MS {
            self.flush(counts)?;
            self.flushed_at = end;
        }
        self.last_start = Some(start);
        self.last_end = end;
        // the recorder's own time is held by the next points filled
        self.pending.record = Nanos::new(u64::try_from(self.host.now().0 - began.0).unwrap_or(0));
        Ok(())
    }

    /// Adds frame `f`'s measures to what the next grid points hold.
    fn measure(&mut self, f: &Frame<'_>, cpu: Nanos<u64>, interval: Nanos<u64>, end: i64) {
        let reads = self.host.read_times();
        let d = reads.since(&self.reads);
        self.reads = reads;
        let p = &mut self.pending;
        p.frames += 1;
        p.cpu = p.cpu.max(cpu);
        p.interval = p.interval.max(interval);
        p.layout = p.layout.max(f.layout);
        p.read += d.read_time;
        p.parse += d.parse_time;
        p.caches_bytes = f.caches_bytes;
        p.group_sums_bytes = f.group_sums_bytes;
        p.items += f.ingested_items;
        if self.last_start.is_some() {
            p.span += Nanos::new(u64::try_from(end - self.last_end).unwrap_or(0));
        }
        let due = self.memory_at.is_none_or(|at| end - at >= i64::from(self.settings.memory_period.get()) * NS_PER_MS);
        if due {
            p.resident_bytes = self.host.resident_bytes();
            self.memory_at = Some(end);
        }
    }

    /// Grid points of the stretch at or before `tick`.
    fn points_to(&self, tick: i64) -> u64 {
        u64::try_from((tick - self.t0).div_euclid(self.period.0) + 1).unwrap_or(0)
    }

    /// Before a frame starting at `start`: the first frame and one after a pause longer than the longest hold start a
    /// stretch at `start`, else the points before `start` hold the frames measured since the last point, or the last
    /// values.
    fn hold_until(&mut self, start: i64, counts: &mut Counts) -> Result<(), StoreError> {
        let (period, hold) = (self.period.0, i64::from(self.settings.hold_max.get()) * NS_PER_MS);
        if !self.started {
            self.series.gap(Tick(start))?;
            self.started = true;
            self.t0 = start;
            self.filled = 0;
            return Ok(());
        }
        if self.filled == 0 {
            return Ok(());
        }
        let last_point = self.t0 + (self.filled.cast_signed() - 1) * period;
        if start - last_point > hold {
            self.series.gap(Tick(start))?;
            self.t0 = start;
            self.filled = 0;
            return Ok(());
        }
        let n = self.points_to(start - 1).saturating_sub(self.filled);
        if n > 0 {
            let values = if self.pending.frames > 0 { self.pending } else { self.held };
            self.series.fill(&values, n)?;
            self.filled += n;
            counts.points += n;
            if self.pending.frames > 0 {
                self.held = self.pending;
                self.pending = self.pending.next();
            }
        }
        Ok(())
    }

    /// Fills the points up to `end` with what is pending, at most [Settings::frame_points_max] of them: earlier ones
    /// past that are a gap, counted.
    fn fill_until(&mut self, end: i64, counts: &mut Counts) -> Result<(), StoreError> {
        let mut n = self.points_to(end).saturating_sub(self.filled);
        let most = u64::from(self.settings.frame_points_max);
        if n > most {
            counts.cut_points += n - most;
            let from = self.t0 + i64::try_from(self.points_to(end) - most).expect("points of a stretch fit ticks") * self.period.0;
            self.series.gap(Tick(from))?;
            self.t0 = from;
            self.filled = 0;
            n = most;
        }
        if n > 0 {
            self.series.fill(&self.pending, n)?;
            self.filled += n;
            counts.points += n;
            self.held = self.pending;
            self.pending = self.pending.next();
        }
        Ok(())
    }

    /// Writes a hitch of frame `f` with `flags`.
    fn hitch(&mut self, f: &Frame<'_>, (cpu, interval): (Nanos<u64>, Nanos<u64>), flags: u32) -> Result<(), StoreError> {
        let lane = f.slowest_lane.unwrap_or(LaneCost { name: "", time: Nanos::new(0) });
        Hitch { cpu, interval, lane_time: lane.time, lane: lane.name }.encode(&mut self.hitch_buf);
        // a late frame's span starts where the frame before started
        let from = match (flags & HITCH_LATE != 0, self.last_start) {
            (true, Some(s)) => s,
            _ => f.start.0,
        };
        self.hitch.push(Tick(from), f.end, flags, &self.hitch_buf)
    }

    /// Seals the open chunks.
    fn flush(&mut self, counts: &mut Counts) -> Result<(), StoreError> {
        self.series.seal()?;
        self.hitch.seal()?;
        counts.flushes += 1;
        Ok(())
    }
}
