//! What the figures share: time along a figure, bars over values, and the texts of numbers.

use eventfull_field::FieldUnit;
use eventfull_spread::{Scale, Spread};
use eventfull_time::{Clock, FloatSecs, Ticks};
use exact_units::{DimOwned, Ratio64};

use crate::heatmap::AxisTick;
use crate::series::{DisplayUnit, LaneDigits};
use crate::time_text::duration;

/// Significant digits of a number in a table or at an axis' end.
pub(super) const DIGITS: u8 = 3;
/// The most ticks a time axis gets.
const TIME_TICKS_MAX: u8 = 10;
/// Round steps of a time axis from a minute up; from there on days, by 1, 2 and 5 times a power of ten.
const LONG_STEPS: [FloatSecs; 12] = [
    FloatSecs::of(60.0),
    FloatSecs::of(120.0),
    FloatSecs::of(300.0),
    FloatSecs::of(600.0),
    FloatSecs::of(1_800.0),
    FloatSecs::of(3_600.0),
    FloatSecs::of(7_200.0),
    FloatSecs::of(10_800.0),
    FloatSecs::of(21_600.0),
    FloatSecs::of(43_200.0),
    FloatSecs::of(86_400.0),
    FloatSecs::of(172_800.0),
];
/// A minute, from where a length is written in its two largest units.
const MINUTE: FloatSecs = FloatSecs::of(60.0);
/// A day, whose number a longer step is rounded in.
const DAY: FloatSecs = FloatSecs::of(86_400.0);

/// The time a figure spans, counted from the track's first tick.
#[derive(Debug, Clone, PartialEq)]
pub struct TimeSpan {
    /// The first tick
    first: i64,
    /// Its length in ticks, above 0
    ticks: i64,
    /// Round times along it, the first at 0; none so near its end that it would touch [Self::end].
    pub marks: Vec<AxisTick>,
    /// Its length as text, which stands at its end.
    pub end: String,
}

impl TimeSpan {
    /// The time from tick `first` to tick `end` of `clock`; one tick at least.
    pub(super) fn new(clock: &Clock, first: i64, end: i64) -> Self {
        let ticks = end.saturating_sub(first).max(1);
        let length = seconds_of(clock, ticks);
        let step = round_time(FloatSecs::of(length.get() / f64::from(TIME_TICKS_MAX)));
        let marks = (0..=TIME_TICKS_MAX)
            .map(|k| f64::from(k) * step.get())
            .take_while(|s| *s < length.get() - step.get() * 0.6 || *s == 0.0)
            .map(|s| AxisTick { at: s / length.get(), text: time_text(FloatSecs::of(s)) })
            .collect();
        Self { first, ticks, marks, end: time_text(length) }
    }

    /// Where `tick` lies along it, 0 to 1.
    pub(super) fn share(&self, tick: i64) -> f64 {
        #[expect(clippy::cast_precision_loss, reason = "a place drawn, not stored")]
        let share = tick.saturating_sub(self.first) as f64 / self.ticks as f64;
        share.clamp(0.0, 1.0)
    }

    /// The ticks from its start to `tick`, held to its length.
    pub(super) fn ticks_to(&self, tick: i64) -> i64 {
        tick.saturating_sub(self.first).clamp(0, self.ticks)
    }

    /// Its length in ticks.
    pub(super) fn ticks(&self) -> i64 {
        self.ticks
    }
}

/// The ticks a sample or a time step stands for, a part of one counted whole.
pub(super) fn ticks_of(period: Ratio64) -> i64 {
    let (ticks, parts) = period.parts();
    i64::try_from(ticks.div_ceil(parts.max(1))).unwrap_or(i64::MAX)
}

/// The length of `ticks` of `clock`.
pub(super) fn seconds_of(clock: &Clock, ticks: i64) -> FloatSecs {
    FloatSecs::of(clock.seconds(Ticks(ticks)).map_or(f64::NAN, |s| s.get().to_f64()))
}

/// `length` as text, to three digits under a minute.
pub(super) fn time_text(length: FloatSecs) -> String {
    duration(length).brief().to_string()
}

/// The smallest round step of time of at least `min`.
fn round_time(min: FloatSecs) -> FloatSecs {
    let min = min.get();
    if min <= 50.0 {
        return FloatSecs::of(crate::heatmap::round_step(min.max(f64::MIN_POSITIVE)));
    }
    let long = LONG_STEPS.into_iter().find(|s| s.get() >= min);
    long.unwrap_or_else(|| FloatSecs::of(crate::heatmap::round_step(min / DAY.get()) * DAY.get()))
}

/// How bars lie along the values.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BarsScale {
    /// Bars of one width.
    Linear,
    /// Bars of one ratio.
    Log,
}

/// Something at a place along the values.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Mark {
    /// Its place, 0 to 1.
    pub at: f64,
    /// The value there, in the track's unit.
    pub value: f64,
}

/// How often which values come: bars side by side.
#[derive(Debug, Clone, PartialEq)]
pub struct Bars {
    /// How they lie along the values.
    pub scale: BarsScale,
    /// Each bar's left and right edge, 0 to 1, and the values in it.
    pub bars: Vec<(f64, f64, u64)>,
    /// The values at the left and the right end, in the track's unit.
    pub ends: (f64, f64),
    /// The width of a bar in the track's unit, where all have one.
    pub width: Option<f64>,
}

impl Bars {
    /// At most `bars_max` bars of `spread` on `scale`, a counted number being `worth`; None where nothing is counted
    /// or all its values are one.
    pub(super) fn new(spread: &Spread, scale: BarsScale, bars_max: usize, worth: f64) -> Option<Self> {
        let bins = spread.bins(if scale == BarsScale::Log { Scale::Log } else { Scale::Linear }, bars_max);
        let (first, last) = (bins.first()?, bins.last()?);
        let (lo, hi) = (first.least, last.end);
        if hi <= lo {
            return None;
        }
        let at = |v: f64| place(scale, (lo, hi), v);
        let bars = bins.iter().map(|b| (at(b.least), at(b.end), b.count)).collect();
        let width = (scale == BarsScale::Linear).then_some((first.end - first.least) * worth);
        Some(Self { scale, bars, ends: (lo * worth, hi * worth), width })
    }

    /// The most values in one bar.
    pub fn most(&self) -> u64 {
        self.bars.iter().map(|b| b.2).max().unwrap_or(0)
    }

    /// The place of `value`, in the track's unit.
    pub(super) fn mark(&self, value: f64) -> Mark {
        Mark { at: place(self.scale, self.ends, value), value }
    }
}

/// Where `v` lies from `lo` to `hi`, held to them.
fn place(scale: BarsScale, (lo, hi): (f64, f64), v: f64) -> f64 {
    let at = match scale {
        BarsScale::Linear => (v - lo) / (hi - lo),
        BarsScale::Log => (v / lo).ln() / (hi / lo).ln(),
    };
    at.clamp(0.0, 1.0)
}

/// The scale to show the values of `spread` on: a ratio where all are above zero and span ten times or more.
pub(super) fn scale_of(spread: &Spread) -> BarsScale {
    match (spread.least(), spread.most()) {
        (Some(lo), Some(hi)) if lo > 0.0 && hi / lo >= 10.0 => BarsScale::Log,
        _ => BarsScale::Linear,
    }
}

/// `unit` as texts take it.
pub(super) fn display(unit: Option<&FieldUnit>) -> DisplayUnit<'_> {
    unit.map_or(DisplayUnit::new("", None), |u| DisplayUnit::new(&u.symbol, u.kind.as_ref().map(DimOwned::as_dim)))
}

/// One value with its unit.
pub(super) fn value_text(v: f64, unit: DisplayUnit<'_>) -> String {
    // zero has no digits worth showing
    let digits = if v == 0.0 { 1 } else { DIGITS };
    LaneDigits::of_value(v, digits, unit).tick_shown(v, unit).to_string()
}

/// Values of one row under one unit: each number, and the unit with the prefix `usual` takes.
pub(super) fn row_texts<const N: usize>(values: [f64; N], usual: f64, unit: DisplayUnit<'_>) -> ([String; N], String) {
    let texts = values.map(|v| LaneDigits::of_value_near(v, usual, DIGITS, unit).number_shown(v, unit).to_string());
    (texts, LaneDigits::of_value(usual, DIGITS, unit).unit_alone(unit).to_string())
}

/// [row_texts] for lengths of time in seconds: from a minute up each is written in its two largest units.
pub(super) fn time_texts<const N: usize>(values: [f64; N], usual: f64) -> ([String; N], String) {
    if values.iter().any(|v| *v >= MINUTE.get()) {
        return (values.map(|v| time_text(FloatSecs::of(v))), String::new());
    }
    row_texts(values, usual, DisplayUnit::new("s", None))
}
