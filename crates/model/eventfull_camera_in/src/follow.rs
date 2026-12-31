//! From what a driver says of each frame to a [FrameMark] and the events between: numbers that go on, times that can
//! be, the rate as measured.
//!
//! Every backend and the fake camera go through it, so they judge alike.

use exact_units::units::Frame;
use exact_units::{Bytes, Count, Index, Nanos};

use crate::format::{Format, Interval};
use crate::recorded::FrameMark;
use crate::stream::{EventOwned, FRAME_MAX, FrameFlags};
use crate::whole::is_cut;

/// Most frames a jump of the driver's numbers may skip and still be believed: 4.6 hours at 60 frames a second.
const LOST_MAX: u32 = 1_000_000;

/// Longest a frame's time may lie before its arrival: an older one is refused.
const STAMP_AGE_MAX: Nanos<u64> = Nanos::new(10_000_000_000);

/// Frames the rate is measured over.
const RATE_FRAMES: u64 = 30;

/// How far the measured interval may lie from the one told last, in parts of a hundred, before it is told again.
const RATE_OFF_PERCENT: u64 = 10;

/// Where a stream's frames and events go: a ring to the reader, or a list.
pub trait Sink {
    /// Takes a frame.
    fn frame(&mut self, mark: FrameMark, bytes: &[u8]);

    /// Takes an event.
    fn event(&mut self, event: EventOwned);
}

/// A frame as its driver hands it over.
#[derive(Debug, Clone, Copy)]
pub struct Raw<'a> {
    /// The driver's number of it, which starts again after 2³² frames.
    pub sequence: u32,
    /// The driver's time, on the clock of its arrival; `None` when it gives none on that clock.
    pub stamp: Option<Nanos<u64>>,
    /// The PC's monotonic time when the program had it.
    pub arrival: Nanos<u64>,
    /// Whether the driver marked it as damaged.
    pub damaged: bool,
    /// Its length, as the driver tells it.
    pub told: Bytes<u64>,
    /// Its bytes; fewer than told when its buffer holds no more.
    pub bytes: &'a [u8],
}

/// Follows a stream's frames.
#[derive(Debug, Clone)]
pub struct Follow {
    format: Format,
    last: Option<(u32, u64)>,
    stamp: Option<Nanos<u64>>,
    may_slow: bool,
    span: Option<(u64, Nanos<u64>)>,
    told: Option<Interval>,
}

impl Follow {
    /// Follows a stream of `format`; `may_slow` when the camera may lower its rate in dim light.
    pub fn new(format: Format, may_slow: bool) -> Self {
        Self {
            format,
            last: None,
            stamp: None,
            may_slow,
            span: None,
            told: format.interval,
        }
    }

    /// Whether the camera may lower its rate in dim light, from now on.
    pub fn set_may_slow(&mut self, may_slow: bool) {
        self.may_slow = may_slow;
    }

    /// Takes the next frame and gives `sink` its mark and bytes, with the events before it.
    pub fn take(&mut self, raw: &Raw<'_>, sink: &mut impl Sink) {
        let number = self.number(raw.sequence, sink);
        let at = Index::new(number);
        let len = u32::try_from(raw.bytes.len()).ok().filter(|len| *len <= FRAME_MAX.get());
        let bytes = match len {
            Some(len) if raw.told.get() == u64::from(len) => Bytes::new(len),
            _ => {
                sink.event(EventOwned::Refused { at, bytes: raw.told });
                return;
            }
        };
        let driver_time = raw.stamp.filter(|stamp| self.can_be(*stamp, raw.arrival));
        if driver_time.is_some() {
            self.stamp = driver_time;
        }
        let flags = FrameFlags {
            damaged: raw.damaged,
            cut: is_cut(&self.format, raw.bytes),
            time_refused: raw.stamp.is_some() && driver_time.is_none(),
        };
        let mark = FrameMark { number: at, driver_time, arrival: raw.arrival, bytes, flags };
        self.rate(number, mark.time(), sink);
        sink.frame(mark, raw.bytes);
    }

    /// The number of the frame the driver counts as `sequence`, telling a gap.
    fn number(&mut self, sequence: u32, sink: &mut impl Sink) -> u64 {
        let Some((before, number)) = self.last else {
            let number = u64::from(sequence);
            self.last = Some((sequence, number));
            return number;
        };
        let step = sequence.wrapping_sub(before);
        let (number, gap) = match step {
            1 => (number.saturating_add(1), None),
            2..=LOST_MAX => (number.saturating_add(u64::from(step)), Some(Some(Count::new(u64::from(step - 1))))),
            // the same number again, a jump back, or one too far to be true
            _ => (number.saturating_add(1), Some(None)),
        };
        self.last = Some((sequence, number));
        if let Some(frames) = gap {
            sink.event(EventOwned::Lost { at: Index::<Frame, u64>::new(number), frames });
            if frames.is_none() {
                self.span = None;
            }
        }
        number
    }

    /// Whether a frame that came at `arrival` can have been stamped at `stamp`.
    fn can_be(&self, stamp: Nanos<u64>, arrival: Nanos<u64>) -> bool {
        let age = arrival.get().checked_sub(stamp.get());
        age.is_some_and(|age| age <= STAMP_AGE_MAX.get()) && self.stamp.is_none_or(|before| stamp.get() > before.get())
    }

    /// Measures the rate over [RATE_FRAMES] and tells it when it left the one told last.
    fn rate(&mut self, number: u64, time: Nanos<u64>, sink: &mut impl Sink) {
        let (Some(asked), Some(told)) = (self.format.interval, self.told) else {
            return;
        };
        let Some((first, since)) = self.span else {
            self.span = Some((number, time));
            return;
        };
        let frames = number.saturating_sub(first);
        if frames < RATE_FRAMES {
            return;
        }
        self.span = Some((number, time));
        let Some(measured) = time.get().checked_sub(since.get()).and_then(|span| Interval::of(Nanos::new(span / frames))) else {
            return;
        };
        if near(measured, told) {
            return;
        }
        // back at what the format says: told by its own numbers
        let measured = if near(measured, asked) { asked } else { measured };
        self.told = Some(measured);
        let dark = self.may_slow && asked.shorter(measured);
        sink.event(EventOwned::RateChanged { asked, measured, dark });
    }
}

/// Whether the two intervals are within [RATE_OFF_PERCENT] of each other.
fn near(a: Interval, b: Interval) -> bool {
    let (a, b) = (a.nanos().get(), b.nanos().get());
    a.abs_diff(b).saturating_mul(100) <= b.saturating_mul(RATE_OFF_PERCENT)
}
