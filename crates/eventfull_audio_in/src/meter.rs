//! What a source measures on a stream as it reads it: levels per channel, the stream's counters and the device clock
//! against the host's. The samples are untouched.
//!
//! [Metering] is the shared handle a server reads; [Metering::wrap] puts a [Metered] stream between the backend and
//! the reader, which feeds each block and event through a [Meter] on the reader's thread.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use exact_units::prefix::{Micro, One};
use exact_units::units::{Block as Blocks, Decibel, Event as Events, Frame, Hertz, Item, Ratio, Sample};
use exact_units::{Count, Fixed, Index, Nanos};
use shrink_wrap::prelude::*;

use crate::clock_fit::{ClockEstimate, ClockFit};
use crate::format::{Format, Rate, SampleKind};
use crate::refusal::RefusalOwned;
use crate::source::CaptureStream;
use crate::stream::{Block, Captured, EventOwned, StopCause, StopCauseOwned, StreamInfo, StreamInfoOwned};

/// A level in dB against full scale (dBFS): 0 dB is a sample at full scale, a sine at full scale has an RMS of -3 dB.
pub type Level = Fixed<Decibel, One, f32>;

/// The level a channel of nothing but zeros reads: far below the quietest sample of any container.
pub const SILENCE_DBFS: f32 = -200.0;

/// The window levels are measured over by default: 50 a second, so a meter follows the signal on a 60 Hz screen.
pub const LEVEL_WINDOW: Nanos<u64> = Nanos::new(20_000_000);

/// How long a held peak holds by default.
pub const PEAK_HOLD: Nanos<u64> = Nanos::new(3_000_000_000);

/// Most points of the clock fit's history; past it every other point goes and the rest are twice as far apart.
pub const CLOCK_POINTS_MAX: usize = 120;

/// How far apart the clock fit's history starts, by the host's clock.
const CLOCK_STEP: Nanos<u64> = Nanos::new(1_000_000_000);

/// A rate in parts per million.
pub type Ppm = Fixed<Ratio, Micro, f64>;

/// One channel's levels over the last window.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq))]
pub struct ChannelLevel {
    /// The largest sample's magnitude.
    pub peak: Level,
    /// The root mean square of the samples.
    pub rms: Level,
    /// The largest peak of the windows over the hold.
    pub held: Level,
    /// Samples at full scale since the stream started: the converter clipped there, or the signal reached it.
    pub full_scale: Count<Sample, u64>,
}

/// Levels per channel over the last window, computed from the samples as the device delivered them.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, PartialEq))]
pub struct Levels<'i> {
    /// The device position just past the window.
    pub at: Index<Frame, u64>,
    /// The window's length.
    pub window: Nanos<u64>,
    /// How long a held peak holds.
    pub hold: Nanos<u64>,
    /// Each channel, in the stream's order.
    pub channels: RefVec<'i, ChannelLevel>,
}

/// What happened to a stream since it was opened, counted from its blocks' flags and its events, and where it stands.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, PartialEq))]
pub struct Counters<'i> {
    /// The stream as opened: format, period, buffer, backend, whether its thread runs at real-time priority.
    pub info: StreamInfo<'i>,
    /// The host time the device was told to start; `None` before it started.
    pub started: Option<Nanos<u64>>,
    /// Blocks received.
    pub blocks: Count<Blocks, u64>,
    /// Frames received.
    pub frames: Count<Frame, u64>,
    /// The device position just past the last block; `None` before the first.
    pub position: Option<Index<Frame, u64>>,
    /// Frames the device counts before its first block's position ([crate::Event::StartOffset]); `None` for none.
    pub start_offset: Option<Count<Frame, u64>>,
    /// Frames waiting in the device's buffer as the last block was read, as the backend reports them.
    pub queued: Option<Count<Frame, u32>>,
    /// Gaps of any kind: frames missing before a block.
    pub gaps: Count<Events, u64>,
    /// Gaps the device flagged itself.
    pub gaps_flagged: Count<Events, u64>,
    /// Frames lost in gaps whose positions tell.
    pub frames_lost: Count<Frame, u64>,
    /// Overruns: frames read from the device that found no room on the host.
    pub overruns: Count<Events, u64>,
    /// Frames dropped by overruns.
    pub overrun_frames: Count<Frame, u64>,
    /// Stalls: the device delivered nothing for a while.
    pub stalls: Count<Events, u64>,
    /// Changes of the device's gain or mute while the stream ran.
    pub state_changes: Count<Events, u64>,
    /// Events the host had no room for.
    pub events_lost: Count<Item, u64>,
    /// Blocks with samples set below their valid bits.
    pub padding_marks: Count<Events, u64>,
    /// Blocks the device marked silent.
    pub silent_blocks: Count<Blocks, u64>,
    /// Blocks the device could not timestamp.
    pub timestamp_errors: Count<Blocks, u64>,
    /// Why the stream stopped; `None` while it runs.
    pub stopped: Option<StopCause<'i>>,
}

/// The device's rate by the host's clock, fitted to every block's host time.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq))]
pub struct ClockFitted {
    /// Frames a second.
    pub rate: Fixed<Hertz, One, f64>,
    /// The rate against the nominal one.
    pub ppm: Ppm,
    /// How far `ppm` can be off either way.
    pub ppm_error: Ppm,
    /// How far the host times stray from the fitted line (root mean square).
    pub residual: Nanos<u64>,
    /// The run length at which `ppm_error` falls to [crate::TRUSTED_PPM], the residual staying as it is.
    pub trusted_after: Nanos<u64>,
    /// Whether `ppm_error` is within [crate::TRUSTED_PPM].
    pub trusted: bool,
}

impl From<ClockEstimate> for ClockFitted {
    fn from(estimate: ClockEstimate) -> Self {
        Self {
            rate: Fixed::try_new(estimate.rate).unwrap_or_default(),
            ppm: Fixed::try_new(estimate.ppm).unwrap_or_default(),
            ppm_error: Fixed::try_new(estimate.ppm_error).unwrap_or_default(),
            residual: estimate.residual,
            trusted_after: estimate.trusted_after,
            trusted: estimate.trusted(),
        }
    }
}

/// The fit at one moment of the stream.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq))]
pub struct ClockPoint {
    /// Host time since the first block.
    pub after: Nanos<u64>,
    /// The rate against the nominal one then.
    pub ppm: Ppm,
    /// How far it could be off then.
    pub ppm_error: Ppm,
}

/// The device clock against the host's: the fit now and how it got there.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, PartialEq))]
pub struct ClockReading<'i> {
    /// The rate the stream was opened at.
    pub nominal: Rate,
    /// The fit now; `None` before three blocks with host times apart.
    pub estimate: Option<ClockFitted>,
    /// Host time since the first block at which the fit first became trusted.
    pub trusted_since: Option<Nanos<u64>>,
    /// The fit over the stream, oldest first, at most [CLOCK_POINTS_MAX] points evenly apart.
    pub history: RefVec<'i, ClockPoint>,
}

/// Levels, counters and the clock fit as they stand: what the live stream sends at each window.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, PartialEq))]
pub struct Live<'i> {
    /// The levels of the last window; `None` before one ended.
    pub levels: Option<Levels<'i>>,
    /// The counters.
    pub counters: Counters<'i>,
    /// The clock fit now.
    pub clock: Option<ClockFitted>,
}

/// Measures one stream: levels per window, counters, the clock fit. Fed each block and event in order.
#[derive(Debug, Clone)]
pub struct Meter {
    format: Format,
    window: Nanos<u64>,
    hold: Nanos<u64>,
    window_frames: u64,
    /// Frames in the window so far.
    filled: u64,
    /// The next sample's channel.
    channel: usize,
    /// Per channel in the window: largest magnitude, sum of squares.
    peaks: Vec<f64>,
    squares: Vec<f64>,
    /// The peaks of the windows over the hold, newest last.
    held: VecDeque<Vec<f64>>,
    held_max: usize,
    levels: Option<LevelsOwned>,
    counters: CountersOwned,
    full_scale: Vec<u64>,
    fit: ClockFit,
    first_host: Option<u64>,
    trusted_since: Option<Nanos<u64>>,
    history: Vec<ClockPoint>,
    step: u64,
}

fn db(value: f64, per: f64) -> Level {
    let level = if value > 0.0 {
        per * value.log10()
    } else {
        f64::from(SILENCE_DBFS)
    };
    #[expect(clippy::cast_possible_truncation, reason = "a level shown to a tenth of a dB")]
    let level = level.max(f64::from(SILENCE_DBFS)) as f32;
    Fixed::try_new(level).unwrap_or_default()
}

impl Meter {
    /// A meter of a stream opened as `info`, with levels over `window` and peaks held over `hold`.
    pub fn new(info: StreamInfoOwned, window: Nanos<u64>, hold: Nanos<u64>) -> Self {
        let format = info.format;
        let channels = usize::from(format.channels.get());
        let window_frames = (u64::from(format.rate.get()).saturating_mul(window.get()) / 1_000_000_000).max(1);
        let held_max = usize::try_from(hold.get() / window.get().max(1)).unwrap_or(usize::MAX).max(1);
        let counters = CountersOwned {
            info,
            started: None,
            blocks: Count::new(0),
            frames: Count::new(0),
            position: None,
            start_offset: None,
            queued: None,
            gaps: Count::new(0),
            gaps_flagged: Count::new(0),
            frames_lost: Count::new(0),
            overruns: Count::new(0),
            overrun_frames: Count::new(0),
            stalls: Count::new(0),
            state_changes: Count::new(0),
            events_lost: Count::new(0),
            padding_marks: Count::new(0),
            silent_blocks: Count::new(0),
            timestamp_errors: Count::new(0),
            stopped: None,
        };
        Self {
            format,
            window,
            hold,
            window_frames,
            filled: 0,
            channel: 0,
            peaks: vec![0.0; channels],
            squares: vec![0.0; channels],
            held: VecDeque::with_capacity(held_max),
            held_max,
            levels: None,
            counters,
            full_scale: vec![0; channels],
            fit: ClockFit::new(format.rate.get()),
            first_host: None,
            trusted_since: None,
            history: Vec::with_capacity(CLOCK_POINTS_MAX),
            step: CLOCK_STEP.get(),
        }
    }

    /// Takes the next thing the stream delivered; true when the levels of a window or a counter changed.
    pub fn take(&mut self, captured: &Captured<'_>) -> bool {
        match captured {
            Captured::Block(block) => self.block(block),
            Captured::Event(event) => {
                self.event(event);
                true
            }
        }
    }

    fn block(&mut self, block: &Block<'_>) -> bool {
        let c = &mut self.counters;
        c.blocks = Count::new(c.blocks.get().saturating_add(1));
        c.frames = Count::new(c.frames.get().saturating_add(u64::from(block.frames.get())));
        c.position = Some(Index::new(block.position.get().saturating_add(u64::from(block.frames.get()))));
        c.queued = block.queued;
        if block.flags.silent {
            c.silent_blocks = Count::new(c.silent_blocks.get().saturating_add(1));
        }
        if block.flags.timestamp_error {
            c.timestamp_errors = Count::new(c.timestamp_errors.get().saturating_add(1));
        } else {
            self.fit_block(block.position.get(), block.host_time.get());
        }
        self.samples(block.samples.as_slice())
    }

    fn fit_block(&mut self, position: u64, host: u64) {
        self.fit.add(position, host);
        let first = *self.first_host.get_or_insert(host);
        let after = host.saturating_sub(first);
        let Some(estimate) = self.fit.estimate() else { return };
        if self.trusted_since.is_none() && estimate.trusted() {
            self.trusted_since = Some(Nanos::new(after));
        }
        let due = self.history.last().map_or(0, |last| last.after.get().saturating_add(self.step));
        if after < due {
            return;
        }
        if self.history.len() >= CLOCK_POINTS_MAX {
            let mut i = 0;
            self.history.retain(|_| {
                i += 1;
                i % 2 == 1
            });
            self.step = self.step.saturating_mul(2);
        }
        let fitted = ClockFitted::from(estimate);
        self.history.push(ClockPoint {
            after: Nanos::new(after),
            ppm: fitted.ppm,
            ppm_error: fitted.ppm_error,
        });
    }

    /// Adds `samples` to the windows; true when one ended.
    fn samples(&mut self, samples: &[u8]) -> bool {
        let width = self.format.sample_bytes().max(1);
        let channels = self.peaks.len().max(1);
        let top = full_scale(&self.format);
        let mut ended = false;
        for sample in samples.chunks_exact(width) {
            let value = magnitude(&self.format, sample);
            if let (Some(peak), Some(square), Some(full)) = (
                self.peaks.get_mut(self.channel),
                self.squares.get_mut(self.channel),
                self.full_scale.get_mut(self.channel),
            ) {
                *peak = peak.max(value);
                *square += value * value;
                if value >= top {
                    *full = full.saturating_add(1);
                }
            }
            self.channel += 1;
            if self.channel >= channels {
                self.channel = 0;
                self.filled += 1;
                if self.filled >= self.window_frames {
                    self.end_window();
                    ended = true;
                }
            }
        }
        ended
    }

    #[expect(clippy::cast_precision_loss, reason = "a window's frames, far below 2^52")]
    fn end_window(&mut self) {
        if self.held.len() >= self.held_max {
            self.held.pop_front();
        }
        self.held.push_back(self.peaks.clone());
        let frames = self.filled as f64;
        let channels = (0..self.peaks.len())
            .map(|i| {
                let held = self.held.iter().filter_map(|peaks| peaks.get(i)).fold(0.0, |a: f64, b| a.max(*b));
                ChannelLevel {
                    peak: db(self.peaks.get(i).copied().unwrap_or(0.0), 20.0),
                    rms: db(self.squares.get(i).copied().unwrap_or(0.0) / frames, 10.0),
                    held: db(held, 20.0),
                    full_scale: Count::new(self.full_scale.get(i).copied().unwrap_or(0)),
                }
            })
            .collect();
        let at = self.counters.position.unwrap_or(Index::new(0));
        self.levels = Some(LevelsOwned { at, window: self.window, hold: self.hold, channels });
        self.peaks.iter_mut().for_each(|p| *p = 0.0);
        self.squares.iter_mut().for_each(|s| *s = 0.0);
        self.filled = 0;
    }

    fn event(&mut self, event: &EventOwned) {
        let c = &mut self.counters;
        let add = |count: &mut Count<Events, u64>| *count = Count::new(count.get().saturating_add(1));
        match event {
            EventOwned::Started { at } => c.started = Some(*at),
            EventOwned::StartOffset { frames } => c.start_offset = Some(*frames),
            EventOwned::Discontinuity { lost, flagged, .. } => {
                add(&mut c.gaps);
                if *flagged {
                    add(&mut c.gaps_flagged);
                }
                if let Some(lost) = lost {
                    c.frames_lost = Count::new(c.frames_lost.get().saturating_add(lost.get()));
                }
            }
            EventOwned::Overrun { frames, .. } => {
                add(&mut c.overruns);
                c.overrun_frames = Count::new(c.overrun_frames.get().saturating_add(frames.get()));
            }
            EventOwned::Stalled { .. } => add(&mut c.stalls),
            EventOwned::StateChanged { .. } => add(&mut c.state_changes),
            EventOwned::EventsLost { count } => c.events_lost = Count::new(c.events_lost.get().saturating_add(count.get())),
            EventOwned::Stopped { cause } => c.stopped = Some(cause.clone()),
            EventOwned::Padding { .. } => add(&mut c.padding_marks),
            EventOwned::Unknown(_) => {}
        }
    }

    /// The levels of the last window; `None` before one ended.
    pub fn levels(&self) -> Option<&LevelsOwned> {
        self.levels.as_ref()
    }

    /// The counters.
    pub const fn counters(&self) -> &CountersOwned {
        &self.counters
    }

    /// The clock fit now.
    pub fn estimate(&self) -> Option<ClockEstimate> {
        self.fit.estimate()
    }

    /// The clock fit now and its history.
    pub fn clock(&self) -> ClockReadingOwned {
        ClockReadingOwned {
            nominal: self.format.rate,
            estimate: self.fit.estimate().map(ClockFitted::from),
            trusted_since: self.trusted_since,
            history: self.history.clone(),
        }
    }

    /// Levels, counters and the clock fit as they stand.
    pub fn live(&self) -> LiveOwned {
        LiveOwned {
            levels: self.levels.clone(),
            counters: self.counters.clone(),
            clock: self.fit.estimate().map(ClockFitted::from),
        }
    }
}

/// The magnitude of `sample` in `format` as a fraction of full scale.
#[expect(clippy::cast_precision_loss, reason = "a level, not a sample value kept")]
fn magnitude(format: &Format, sample: &[u8]) -> f64 {
    match (format.kind, sample) {
        (SampleKind::Float, &[a, b, c, d]) => f64::from(f32::from_le_bytes([a, b, c, d])).abs(),
        (SampleKind::Float, &[a, b, c, d, e, f, g, h]) => f64::from_le_bytes([a, b, c, d, e, f, g, h]).abs(),
        (SampleKind::Float | SampleKind::Unknown(_), _) => 0.0,
        (SampleKind::Int, _) => {
            let bytes = sample.len().min(8);
            let mut word = [0u8; 8];
            word.get_mut(8 - bytes..)
                .unwrap_or_default()
                .copy_from_slice(sample.get(..bytes).unwrap_or_default());
            let value = i64::from_le_bytes(word);
            (value as f64 / 2f64.powi(63)).abs()
        }
    }
}

/// The magnitude from which a sample counts as at full scale: the largest positive code of the valid bits, or 1.0.
fn full_scale(format: &Format) -> f64 {
    match format.kind {
        SampleKind::Int => {
            let valid = i32::from(format.valid.get().clamp(2, 64));
            1.0 - 2f64.powi(1 - valid)
        }
        SampleKind::Float | SampleKind::Unknown(_) => 1.0,
    }
}

/// What a [Metering] holds.
#[derive(Debug, Default)]
struct Held {
    meter: Option<Meter>,
    /// Bumped at each change a reader may want.
    version: u64,
    wakers: Vec<Waker>,
    /// Whether a [Metered] stream is open.
    open: bool,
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

    /// Measures `stream` from here on: the readings of an earlier stream go.
    pub fn wrap<S: CaptureStream>(&self, stream: S) -> Metered<S> {
        let meter = Meter::new(stream.info().clone(), LEVEL_WINDOW, PEAK_HOLD);
        let mut held = self.held();
        held.meter = Some(meter);
        held.open = true;
        Self::changed(&mut held);
        Metered { stream, metering: self.clone() }
    }

    fn changed(held: &mut Held) {
        held.version = held.version.wrapping_add(1);
        held.wakers.drain(..).for_each(Waker::wake);
    }

    fn take(&self, captured: &Captured<'_>) {
        let mut held = self.held();
        let changed = held.meter.as_mut().is_some_and(|meter| meter.take(captured));
        if changed {
            Self::changed(&mut held);
        }
    }

    fn close(&self) {
        let mut held = self.held();
        held.open = false;
        Self::changed(&mut held);
    }

    /// Whether a stream it measures is open.
    pub fn open(&self) -> bool {
        self.held().open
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
        self.held().meter.as_ref().map(Meter::live)
    }

    /// The readings once they changed since `seen`, which it moves on; pending until then.
    pub fn poll_live(&self, seen: &mut u64, cx: &mut Context<'_>) -> Poll<LiveOwned> {
        let mut held = self.held();
        if held.version != *seen
            && let Some(live) = held.meter.as_ref().map(Meter::live)
        {
            *seen = held.version;
            return Poll::Ready(live);
        }
        if !held.wakers.iter().any(|waker| waker.will_wake(cx.waker())) {
            held.wakers.push(cx.waker().clone());
        }
        Poll::Pending
    }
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
        self.metering.close();
    }
}
