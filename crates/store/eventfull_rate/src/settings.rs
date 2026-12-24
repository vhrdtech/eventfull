//! What a rate is counted with: the window, the step between windows, the filter on a field, the span of the input.

use eventfull_field::{Filter, FilterError, FilterOwned};
use eventfull_time::TickSpan;
use exact_units::{Nanos, Ratio64};
use shrink_wrap::prelude::*;

/// Buckets a window spans at most: the window over the greatest common divisor of the window and the step.
pub const BUCKETS_MAX: u64 = 1 << 16;

/// The settings of one rate result: a rerun with other settings is another run.
///
/// Window `k` spans `[k * step, k * step + window)` ticks of the input's clock, from its tick 0, and its sample is the
/// number of items starting in it that pass the filter, at the window's start. Windows overlap when `window` is over
/// `step`, and leave items between them uncounted when it is under.
#[derive_shrink_wrap(owned, derive(Debug, Clone, PartialEq))]
pub struct Settings<'i> {
    /// The width of a window.
    pub window: Nanos<u64>,
    /// From a window's start to the next one's: the period of the result's series.
    pub step: Nanos<u64>,
    /// Only items whose field passes are counted; None: every item.
    pub filter: Option<Filter<'i>>,
    /// The stretch of the input counted, on its clock: the windows that overlap it, items outside it not counted. None:
    /// from the first window holding the input's first item to the last holding its last.
    pub span: Option<TickSpan>,
    /// Which of several rate results of one input this is: 0 the first, any other number a series track of its own
    /// beside it ([derived_dimensions](eventfull_store::describe::derived_dimensions)). A record without it is of 0.
    #[default = 0]
    pub instance: u32,
}

/// Why settings are refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsError {
    /// The window or the step is 0.
    Zero,
    /// The window or the step is no whole number of the input's ticks, or past 2^63 of them.
    Ticks,
    /// The window spans more than [BUCKETS_MAX] buckets: the window over the greatest common divisor of it and the step.
    Buckets,
    /// The filter is out of its ranges.
    Filter(FilterError),
    /// The span is empty.
    Span,
}

impl core::fmt::Display for SettingsError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Zero => f.write_str("the window or the step is 0"),
            Self::Ticks => f.write_str("the window or the step is no whole number of the input's ticks, or past 2^63 of them"),
            Self::Buckets => f.write_str("the window spans more than 2^16 of the window and step's greatest common divisor"),
            Self::Span => f.write_str("the span is empty"),
            Self::Filter(e) => write!(f, "the filter: {e}"),
        }
    }
}

impl std::error::Error for SettingsError {}

impl SettingsOwned {
    /// Every item, in windows of `window` a `step` apart, over the whole input.
    pub fn every(window: Nanos<u64>, step: Nanos<u64>) -> Self {
        Self { window, step, filter: None, span: None, instance: 0 }
    }

    /// Refused when a field is out of its range; the window and the step are checked against a clock by
    /// [Windows::new].
    pub fn check(&self) -> Result<(), SettingsError> {
        if self.window.get() == 0 || self.step.get() == 0 {
            return Err(SettingsError::Zero);
        }
        if let Some(f) = &self.filter {
            f.check().map_err(SettingsError::Filter)?;
        }
        if self.span.is_some_and(|s| s.start() >= s.end()) {
            return Err(SettingsError::Span);
        }
        Ok(())
    }
}

/// A window and a step in ticks of the input's clock, and the buckets they are counted in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Windows {
    /// The window's ticks.
    pub(crate) window: u64,
    /// The step's ticks.
    pub(crate) step: u64,
    /// A bucket's ticks: the greatest common divisor of the window and the step, so every window's ends fall on
    /// bucket ends.
    pub(crate) bucket: u64,
}

impl Windows {
    /// The `window` and `step` on a clock of `ticks_per_second`; refused when either is 0, no whole number of ticks or
    /// past 2^63 of them, or the window spans more than [BUCKETS_MAX] buckets.
    pub fn new(window: Nanos<u64>, step: Nanos<u64>, ticks_per_second: Ratio64) -> Result<Self, SettingsError> {
        let (window, step) = (ticks(window, ticks_per_second)?, ticks(step, ticks_per_second)?);
        let bucket = gcd(window, step);
        if window / bucket > BUCKETS_MAX {
            return Err(SettingsError::Buckets);
        }
        Ok(Self { window, step, bucket })
    }

    /// The window in ticks.
    pub fn window(&self) -> u64 {
        self.window
    }

    /// The step in ticks: the result's period.
    pub fn step(&self) -> u64 {
        self.step
    }

    /// The buckets a window spans: a count per channel each, while the window is counted.
    pub fn buckets(&self) -> u64 {
        self.window / self.bucket
    }
}

/// `d` in ticks of a clock of `ticks_per_second`: refused when 0, not whole or past 2^63.
fn ticks(d: Nanos<u64>, ticks_per_second: Ratio64) -> Result<u64, SettingsError> {
    if d.get() == 0 {
        return Err(SettingsError::Zero);
    }
    let per_nano = Ratio64::int(1_000_000_000)
        .and_then(|n| ticks_per_second.checked_div(n))
        .ok_or(SettingsError::Ticks)?;
    let t = Ratio64::int(d.get()).and_then(|d| d.checked_mul(per_nano)).ok_or(SettingsError::Ticks)?;
    match t.parts() {
        (n, 1) if i64::try_from(n).is_ok() => Ok(n),
        _ => Err(SettingsError::Ticks),
    }
}

/// The greatest common divisor of `a` and `b`, both over 0.
fn gcd(mut a: u64, mut b: u64) -> u64 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}
