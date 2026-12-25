//! What bursts are found with: the envelope and the background, the onset criteria with their hysteresis, the minimum
//! gap, the longest burst and the frames of the centroid's spectrum.

use eventfull_time::TickSpan;
use exact_units::prefix::{Deci, One};
use exact_units::units::{Decibel, Hertz};
use exact_units::{Fixed, Micros};
use shrink_wrap::prelude::*;

/// A sample rate: values a second of the channel read.
pub type SampleRate = Fixed<Hertz, One, f64>;

/// A level or a ratio in tenths of a decibel.
pub type Db = Fixed<Decibel, Deci, i16>;

/// A criterion's two thresholds: a burst starts where its value reaches `on` and may end where it falls under `off`.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq, Hash))]
pub struct Hysteresis {
    /// The value a burst starts at, at least.
    pub on: Db,
    /// The value under which a burst ends, at most `on`.
    pub off: Db,
}

impl Hysteresis {
    /// `on` and `off` in whole decibels, saturating at the range of [Db].
    pub fn db(on: i16, off: i16) -> Self {
        Self {
            on: Db::new(on.saturating_mul(10)),
            off: Db::new(off.saturating_mul(10)),
        }
    }

    /// `on` and `off` as power ratios.
    pub(crate) fn powers(&self) -> (f64, f64) {
        (power(self.on), power(self.off))
    }
}

/// The settings of one bursts result: a rerun with other settings is another run.
///
/// The envelope is the short-term mean square of the channel read, the background its long-term mean square, both
/// exponential averages over their time constants. A burst starts at the first sample where every criterion set holds
/// its `on`, and ends at the first sample where one falls under its `off`, unless every one holds its `on` again
/// within [Self::gap]: then the burst goes on, so one crack is one burst. The background holds still during a burst.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq, Hash))]
pub struct Settings {
    /// The input's channel read, from 0.
    pub channel: u32,
    /// The time constant of the envelope.
    pub short: Micros<u32>,
    /// The time constant of the background. With a ratio criterion, no burst starts for this long after the input
    /// starts, breaks off or a burst is cut: the background averages the samples seen so far meanwhile. After a cut it
    /// learns the long sound, which is no burst then.
    pub long: Micros<u32>,
    /// The envelope's level relative to full scale (a mean square of 1, a full-scale square wave): the energy
    /// threshold. None: no level criterion.
    pub level: Option<Hysteresis>,
    /// The envelope over the background, as a power ratio: the short-term to long-term average ratio. None: no ratio
    /// criterion.
    pub ratio: Option<Hysteresis>,
    /// How long the envelope stays under a criterion's `off` before a burst ends: the minimum gap between two bursts.
    pub gap: Micros<u32>,
    /// The longest burst: one this long is cut there, marked so, and the background starts afresh.
    pub longest: Micros<u32>,
    /// Points of the frames whose powers average into a burst's spectrum, a power of two from 16 to [FFT_MAX]. The
    /// frames are Hann windowed and centred every `fft / 2` samples from the burst's start to its end.
    pub fft: u32,
    /// Which of several bursts results of one input this is: 0 the first, any other number an events track of its own
    /// beside it ([derived_dimensions](eventfull_store::describe::derived_dimensions)). A record without it is of 0.
    #[default = 0]
    pub instance: u32,
    /// The stretch of the input read, on its clock: only samples whose ticks lie in it. None: all of it. A record
    /// without it read all of it.
    #[default = None]
    pub span: Option<TickSpan>,
}

/// Most points of the centroid's frames: 2^16.
pub const FFT_MAX: u32 = 1 << 16;

/// Why settings are refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsError {
    /// Neither a level nor a ratio criterion.
    Criteria,
    /// A criterion's `off` above its `on`.
    Hysteresis,
    /// `short` is 0 or not under `long`.
    Averages,
    /// `gap` or `longest` is 0, or `longest` not over `gap`.
    Durations,
    /// `fft` is not a power of two from 16 to [FFT_MAX].
    Fft,
    /// A time is under one sample, or past 2^32 samples, at the input's rate.
    Rate,
    /// The span is empty.
    Span,
}

impl core::fmt::Display for SettingsError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            Self::Criteria => "neither a level nor a ratio criterion",
            Self::Hysteresis => "a criterion ends above where it starts",
            Self::Averages => "the envelope's time constant is 0 or not under the background's",
            Self::Durations => "the gap or the longest burst is 0, or the longest burst not over the gap",
            Self::Fft => "the centroid's frames are a power of two from 16 to 2^16 points",
            Self::Rate => "a time under one sample or past 2^32 samples at the input's rate",
            Self::Span => "the span is empty",
        })
    }
}

impl std::error::Error for SettingsError {}

impl Default for Settings {
    /// Cracks and clicks in sound sampled at 48 to 192 kHz: an envelope over 250 us, a background over 500 ms, a
    /// burst from -70 dBFS and 12 dB over the background on, under -76 dBFS or 6 dB over it off, a gap of 5 ms,
    /// bursts of at most 1 s, centroid frames of 256 points, channel 0.
    fn default() -> Self {
        Self {
            channel: 0,
            short: Micros::new(250),
            long: Micros::new(500_000),
            level: Some(Hysteresis::db(-70, -76)),
            ratio: Some(Hysteresis::db(12, 6)),
            gap: Micros::new(5_000),
            longest: Micros::new(1_000_000),
            fft: 256,
            instance: 0,
            span: None,
        }
    }
}

impl Settings {
    /// Refused when a field is out of its range; the times are checked against a rate by [Self::samples].
    pub fn check(&self) -> Result<(), SettingsError> {
        if self.level.is_none() && self.ratio.is_none() {
            return Err(SettingsError::Criteria);
        }
        if [self.level, self.ratio].iter().flatten().any(|h| h.off.get() > h.on.get()) {
            return Err(SettingsError::Hysteresis);
        }
        if self.short.get() == 0 || self.short.get() >= self.long.get() {
            return Err(SettingsError::Averages);
        }
        if self.gap.get() == 0 || self.longest.get() <= self.gap.get() {
            return Err(SettingsError::Durations);
        }
        if !(16..=FFT_MAX).contains(&self.fft) || !self.fft.is_power_of_two() {
            return Err(SettingsError::Fft);
        }
        if self.span.is_some_and(|s| s.start() >= s.end()) {
            return Err(SettingsError::Span);
        }
        Ok(())
    }

    /// `time` in samples at `rate`, rounded to the nearest; refused under one sample or past 2^32.
    pub fn samples(time: Micros<u32>, rate: SampleRate) -> Result<u64, SettingsError> {
        let n = libm::round(f64::from(time.get()) * rate.get() / 1e6);
        if !(1.0..=4_294_967_296.0).contains(&n) {
            return Err(SettingsError::Rate);
        }
        // a whole number from 1 to 2^32
        Ok(n as u64)
    }
}

/// A level in dB as a power ratio: 10^(dB / 10).
// spirit-level: allow(C0033) a ratio of two powers, dimensionless: the per-sample arithmetic of the criteria
fn power(db: Db) -> f64 {
    libm::pow(10.0, f64::from(db.get()) / 100.0)
}
