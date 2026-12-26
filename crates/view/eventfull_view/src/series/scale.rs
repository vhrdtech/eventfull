//! A series' value axis: linear or logarithmic, bounds on round numbers around its data, written exactly, and the map
//! from a value to a point across its lane.
//!
//! A log axis is symmetric: values within its floor of zero, either side, are spaced linearly, and each decade past it
//! takes the same room. Zero, negative values and a meter's quiet stretch near zero all stay on the axis, on the side
//! of their sign; nothing is dropped or clamped. The floor is the decade under the smallest magnitude the data holds
//! away from zero (from each scale's own extent), and lies 1 to [LOG_DECADES_MAX] decades under the top.

use std::fmt::{self, Write as _};

use exact_units::format::Value;
use exact_units::{Fraction, Magnitude};
use shrink_wrap::prelude::*;

use crate::axis::Orientation;
use crate::digits::StackText;

use super::lane_digits::{LaneDigits, bound_shown, plain_shown};
use super::units::DisplayUnit;

/// Mantissas of a round bound, in tenths: 1, 1.2, 1.5, 2, 2.5, 3, 4, 5, 6, 8 and 10 times a power of ten.
pub const ROUND_TENTHS: [i64; 11] = [10, 12, 15, 20, 25, 30, 40, 50, 60, 80, 100];
/// Mantissas of a round step between bounds, in tenths: 1, 2, 2.5 and 5 times a power of ten.
pub(super) const STEP_TENTHS: [i64; 5] = [10, 20, 25, 50, 100];
/// Whole numbers under this are exact in an `f64`: 2^53.
pub(super) const STEPS_MAX: f64 = 9_007_199_254_740_992.0;
/// A value this share above a round bound still fits under it: data from a float scale lands a few ulps past.
pub const ROUND_SLACK: f64 = 1e-9;

/// A round number, `mantissa` times ten to `exp10`: written exactly, never rounded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Round {
    /// The digits.
    pub mantissa: i64,
    /// The power of ten.
    pub exp10: i32,
}

impl Round {
    /// Zero.
    pub const ZERO: Self = Self { mantissa: 0, exp10: 0 };

    /// The nearest `f64`.
    ///
    /// # Panics
    ///
    /// Only on a broken invariant of this crate: the digits of a `Round` and its exponent are a plain decimal.
    pub fn value(self) -> f64 {
        #[cfg(test)]
        tests::PARSES.with(|n| n.set(n.get() + 1));
        // the decimal parses to the nearest f64, where a multiplication by a power of ten would round twice
        let mut t = StackText::<32>::new();
        write!(t, "{}e{}", self.mantissa, self.exp10).expect("an i64 and an i32 fit 32 bytes");
        t.as_str().parse().expect("a decimal with an exponent parses as f64")
    }

    /// The decimal that writes the finite `x` shortest and reads back as `x`: 0.1 is one tenth.
    ///
    /// # Panics
    ///
    /// Only on an `x` that is not finite, or a broken invariant of the standard library: a finite f64 writes as at most
    /// 17 digits and an exponent.
    pub(crate) fn of(x: f64) -> Self {
        assert!(x.is_finite(), "a round number is finite, not {x}");
        let mut t = StackText::<32>::new();
        write!(t, "{x:e}").expect("17 digits, a sign, a point and an exponent fit 32 bytes");
        let (number, exp) = t.as_str().split_once('e').expect("the exponent form has an e");
        let (whole, part) = number.split_once('.').unwrap_or((number, ""));
        let digits = |s: &str, m: i64| s.bytes().filter(u8::is_ascii_digit).fold(m, |m, b| m * 10 + i64::from(b - b'0'));
        let mantissa = digits(part, digits(whole, 0));
        if mantissa == 0 {
            return Self::ZERO;
        }
        let exp: i32 = exp.parse().expect("the exponent is an integer");
        let places = i32::try_from(part.len()).expect("at most 16 decimals");
        Self {
            mantissa: if x < 0.0 { -mantissa } else { mantissa },
            exp10: exp - places,
        }
    }

    /// As people read it, with a true minus sign and a thin space between thousands: "12", "0.3", "−2 500".
    pub fn text(self) -> String {
        self.shown().to_string()
    }

    /// [Self::text], written straight into a formatter: every digit, in no prefix.
    pub(crate) fn shown(self) -> impl fmt::Display {
        plain_shown(self.exact())
    }

    /// The power of ten from a thousandth to a hundredth of `span`, finite and above zero: the step tight bounds lie on
    /// ([ValueRange::tight]).
    pub(super) fn tight_step(span: f64) -> Self {
        #[expect(clippy::cast_possible_truncation, reason = "the decimal exponent of a finite f64")]
        let exp10 = span.log10().floor() as i32 - 2;
        Self { mantissa: 1, exp10 }
    }

    /// The negation.
    pub fn negated(self) -> Self {
        Self { mantissa: -self.mantissa, exp10: self.exp10 }
    }
}

/// The smallest round number at or above `x > 0`, within [ROUND_SLACK], from [ROUND_TENTHS]; None for a value that is not finite and
/// above zero.
pub fn round_up(x: f64) -> Option<Round> {
    round_up_of(x, &ROUND_TENTHS)
}

/// The smallest of `x > 0` rounded up to one of `tenths` times a power of ten, within [ROUND_SLACK].
pub(super) fn round_up_of(x: f64, tenths: &[i64]) -> Option<Round> {
    if !(x.is_finite() && x > 0.0) {
        return None;
    }
    #[expect(clippy::cast_possible_truncation, reason = "the decimal exponent of a finite f64")]
    let e = x.log10().floor() as i32;
    for e in [e - 1, e, e + 1] {
        for &m in tenths {
            let r = Round { mantissa: m, exp10: e - 1 };
            if r.value() >= x * (1.0 - ROUND_SLACK) {
                return Some(r);
            }
        }
    }
    None
}

/// The value range a lane draws: two round bounds, the lower under the upper.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ValueRange {
    /// The lower bound.
    pub lo: Round,
    /// The upper bound.
    pub hi: Round,
}

impl ValueRange {
    /// From -1 to 1: the range of data that says nothing of its own.
    pub const UNIT: Self = Self {
        lo: Round { mantissa: -1, exp10: 0 },
        hi: Round { mantissa: 1, exp10: 0 },
    };

    /// The round range around data from `min` to `max`. Data on both sides of zero gets a round bound on each side;
    /// data on one side starts at zero when it lies nearer zero than its own span, else both bounds are multiples
    /// of a round step of about half the span. Data without a span or not finite gets [Self::UNIT] or a range
    /// around its one value.
    pub fn around(min: f64, max: f64) -> Self {
        if !(min.is_finite() && max.is_finite()) || min > max {
            return Self::UNIT;
        }
        if min == max {
            return match round_up(min.abs()) {
                Some(r) => Self { lo: r.negated(), hi: r },
                None => Self::UNIT,
            };
        }
        if min < 0.0 && max > 0.0 {
            return match (round_up(-min), round_up(max)) {
                (Some(lo), Some(hi)) => Self { lo: lo.negated(), hi },
                _ => Self::UNIT,
            };
        }
        let span = max - min;
        let (near, far) = if max <= 0.0 { (-max, -min) } else { (min, max) };
        let r = if near <= span {
            round_up(far).map(|hi| Self { lo: Round::ZERO, hi })
        } else {
            round_up_of(span / 2.0, &STEP_TENTHS).and_then(|step| {
                let s = step.value();
                #[expect(clippy::cast_possible_truncation, reason = "steps within a finite range")]
                let (a, b) = ((near / s).floor() as i64, (far / s).ceil() as i64);
                Some(Self {
                    lo: Round { mantissa: a.checked_mul(step.mantissa)?, exp10: step.exp10 },
                    hi: Round { mantissa: b.checked_mul(step.mantissa)?, exp10: step.exp10 },
                })
            })
        };
        match (r, max <= 0.0) {
            (Some(r), true) => Self { lo: r.hi.negated(), hi: r.lo.negated() },
            (Some(r), false) => r,
            (None, _) => Self::UNIT,
        }
    }

    /// The range from `min` to `max`, its bounds rounded outward to a power of ten from a thousandth to a hundredth of
    /// their span, so its ticks stay short; [Self::around] data without a span.
    pub fn tight(min: f64, max: f64) -> Self {
        let span = max - min;
        if !(span.is_finite() && span > 0.0) {
            return Self::around(min, max);
        }
        let Round { exp10, .. } = Round::tight_step(span);
        let step = Round { mantissa: 1, exp10 }.value();
        // past what an f64 counts one by one the value itself is the bound
        let of = |v: f64, whole: fn(f64) -> f64| {
            let n = whole(v / step);
            if n == 0.0 {
                Round::ZERO
            } else if n.abs() < STEPS_MAX {
                #[expect(clippy::cast_possible_truncation, reason = "a whole number under 2^53")]
                let mantissa = n as i64;
                Round { mantissa, exp10 }
            } else {
                Round::of(v)
            }
        };
        Self { lo: of(min, f64::floor), hi: of(max, f64::ceil) }
    }

    /// The range from minus its bound of the larger magnitude to plus it: zero in its middle.
    #[must_use]
    pub fn mirrored(self) -> Self {
        let magnitude = |r: Round| Round { mantissa: r.mantissa.abs(), ..r };
        let hi = magnitude(self.lo).max_by_value(magnitude(self.hi));
        Self { lo: hi.negated(), hi }
    }

    /// The range widened to hold zero.
    #[must_use]
    pub fn with_zero(self) -> Self {
        Self {
            lo: if self.lo.value() > 0.0 { Round::ZERO } else { self.lo },
            hi: if self.hi.value() < 0.0 { Round::ZERO } else { self.hi },
        }
    }

    /// The lowest and highest values that fit in the range: its bounds, widened by [ROUND_SLACK] as rounding them
    /// up allows.
    pub fn fit_bounds(&self) -> (f64, f64) {
        let (lo, hi) = (self.lo.value(), self.hi.value());
        (lo - lo.abs() * ROUND_SLACK, hi + hi.abs() * ROUND_SLACK)
    }

    /// Whether the bounds are a value and its negation.
    pub fn symmetric(&self) -> bool {
        self.lo == self.hi.negated()
    }

    /// The range in words with its unit, in the prefix of [LaneDigits::of_range]: "±12 A", "0 to 5 V", "±250 mm",
    /// "−3 to 9". The bounds are round, written exactly.
    pub fn text<'u>(&self, unit: impl Into<DisplayUnit<'u>>) -> String {
        self.shown(unit).to_string()
    }

    /// [Self::text], written straight into a formatter.
    pub(crate) fn shown<'u>(self, unit: impl Into<DisplayUnit<'u>>) -> impl fmt::Display + 'u {
        let unit = unit.into();
        fmt::from_fn(move |f| {
            if unit.is_empty() {
                return if self.symmetric() {
                    write!(f, "\u{b1}{}", self.hi.shown())
                } else {
                    write!(f, "{} to {}", self.lo.shown(), self.hi.shown())
                };
            }
            // with a unit, the bounds in the lane's prefix: "±250 mm"; exact, whatever digits the lane writes
            let d = LaneDigits::of_range(self, Digits::DEFAULT.get(), unit);
            if self.symmetric() {
                write!(f, "\u{b1}{}", d.round_shown(self.hi, unit))?;
            } else {
                write!(f, "{} to {}", d.round_shown(self.lo, unit), d.round_shown(self.hi, unit))?;
            }
            write!(f, "{}", d.unit_shown(unit))
        })
    }
}

/// A unit after a number: a space and the unit, nothing without one.
pub(super) struct Unit<'a>(pub &'a str);

impl fmt::Display for Unit<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.0.is_empty() { Ok(()) } else { write!(f, " {}", self.0) }
    }
}

/// How a series lane spaces values across its lanes, saved per lane ([crate::LaneDef]); lanes that share a scale share
/// it too.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default), ww_repr = u4)]
pub enum ValueScale {
    /// Equal steps of value take equal room.
    #[default]
    Linear,
    /// Each decade takes equal room, symmetric about zero: linear within the axis' floor of zero.
    Log,
}

impl ValueScale {
    /// The other scale: what the toggle picks.
    pub fn toggled(self) -> Self {
        match self {
            Self::Linear | Self::Unknown(_) => Self::Log,
            Self::Log => Self::Linear,
        }
    }

    /// Its name in a menu and a status line: "linear", "log".
    pub fn name(self) -> &'static str {
        match self {
            Self::Linear | Self::Unknown(_) => "linear",
            Self::Log => "log",
        }
    }
}

/// The most decades a log axis spans under its top.
pub const LOG_DECADES_MAX: i32 = 6;

/// A value axis: its range and how values are spaced in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ValueAxis {
    /// The bounds: on a log axis around data each is zero or a signed power of ten; bounds a person gave
    /// ([super::RangeRule::Bounds]) stay as given.
    pub range: ValueRange,
    /// On a log axis, the decade under which values are spaced linearly: `10^floor` is its first decade; None on a
    /// linear axis.
    pub log_floor: Option<i32>,
}

impl ValueAxis {
    /// A linear axis over `range`.
    pub const fn linear(range: ValueRange) -> Self {
        Self { range, log_floor: None }
    }

    /// The axis over exactly `range`, spaced by `scale`: a log axis' floor by the rule of one around data ([Extents::axis]),
    /// the bounds taken as the data.
    pub(crate) fn over(range: ValueRange, scale: ValueScale) -> Self {
        let log_floor = match scale {
            ValueScale::Linear | ValueScale::Unknown(_) => None,
            ValueScale::Log => {
                let top = range.lo.decade_above().max(range.hi.decade_above()).unwrap_or(0);
                let near = if range.lo.mantissa > 0 {
                    range.lo.decade()
                } else if range.hi.mantissa < 0 {
                    range.hi.decade()
                } else {
                    // the nearer bound's decade; none where one is zero
                    range.lo.decade().zip(range.hi.decade()).map(|(a, b)| a.min(b) - 1)
                };
                Some(log_floor(top, near))
            }
        };
        Self { range, log_floor }
    }

    /// The axis with zero in its middle ([ValueRange::mirrored]): negative and positive values on one scale, each half
    /// the lane.
    #[must_use]
    pub fn mirrored(self) -> Self {
        Self { range: self.range.mirrored(), ..self }
    }

    /// How it spaces values.
    pub fn scale(&self) -> ValueScale {
        if self.log_floor.is_some() {
            ValueScale::Log
        } else {
            ValueScale::Linear
        }
    }

    /// The lowest and highest values that fit on it ([ValueRange::fit_bounds]).
    pub fn fit_bounds(&self) -> (f64, f64) {
        self.range.fit_bounds()
    }

    /// The axis in words with its unit: "±12 A", "0 to 5 V"; a log axis "log 0 to 100 mA".
    pub fn text<'u>(&self, unit: impl Into<DisplayUnit<'u>>) -> String {
        self.shown(unit).to_string()
    }

    /// [Self::text], written straight into a formatter.
    pub(crate) fn shown<'u>(self, unit: impl Into<DisplayUnit<'u>>) -> impl fmt::Display + 'u {
        let unit = unit.into();
        fmt::from_fn(move |f| match self.log_floor {
            None => write!(f, "{}", self.range.shown(unit)),
            Some(_) => write!(f, "log {} to {}", bound_shown(self.range.lo, unit), bound_shown(self.range.hi, unit)),
        })
    }

    /// The axis that holds both: the wider bounds, and the lower floor of two log axes. Axes of two scales give
    /// `self`.
    pub fn union(self, other: Self) -> Self {
        if self.scale() != other.scale() {
            return self;
        }
        let pick = |a: Round, b: Round, lower: bool| if (a.value() < b.value()) == lower { a } else { b };
        Self {
            range: ValueRange {
                lo: pick(self.range.lo, other.range.lo, true),
                hi: pick(self.range.hi, other.range.hi, false),
            },
            log_floor: self.log_floor.zip(other.log_floor).map(|(a, b)| a.min(b)),
        }
    }
}

/// How many significant digits a lane writes its values with (TL-45), saved per lane ([crate::LaneDef::digits]).
///
/// Texts read at a glance, an event lane's labels, take this many. A readout, the value at the cursor, a tooltip or a
/// packet's fields, takes one more ([Self::readout]), so nearby samples differ: on a range of ±12 A, 3 digits write
/// 0.1 A steps and the readout 0.01 A. A series lane counts them at its range's larger bound, or over its span as
/// [DigitsFrom] says; a decoded field at its own value. Value ticks and range texts are round numbers, written exactly in the lane's prefix: rounded, a label
/// would name another value than the one it marks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Digits(u8);

impl Digits {
    /// The digits of a lane that sets none: 3, its readout 4.
    pub const DEFAULT: Self = Self(3);
    /// The fewest a lane may set.
    pub const MIN: u8 = 1;
    /// The most a lane may set: past 15, an `f64` holds no more decimal digits.
    pub const MAX: u8 = 15;

    /// `n` digits; None outside [Self::MIN] to [Self::MAX].
    pub const fn new(n: u8) -> Option<Self> {
        if n >= Self::MIN && n <= Self::MAX { Some(Self(n)) } else { None }
    }

    /// How many: [Self::MIN] to [Self::MAX].
    pub const fn get(self) -> u8 {
        self.0
    }

    /// The digits of a readout: one more.
    pub const fn readout(self) -> u8 {
        self.0 + 1
    }

    /// One more, up to [Self::MAX]; None past it.
    pub const fn more(self) -> Option<Self> {
        Self::new(self.0 + 1)
    }

    /// One fewer, down to [Self::MIN]; None past it.
    pub const fn fewer(self) -> Option<Self> {
        Self::new(self.0.saturating_sub(1))
    }
}

impl Default for Digits {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// Where a series lane counts its significant digits (TL-45), saved per lane ([crate::LaneDef::digits_from]).
///
/// The prefix always comes from the range's larger bound; this says how many decimals follow. The two differ only on
/// a range that keeps clear of zero, narrow against its bounds: on 1000.1 to 1000.3 with 3 digits, the bound writes
/// "1000" for every sample, the span "1000.100".
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default), ww_repr = u4)]
pub enum DigitsFrom {
    /// At the range's larger bound, or over its span where that writes more decimals: every sample of a narrow range
    /// far from zero tells apart. A range through zero spans at least its larger bound, so the bound decides.
    #[default]
    Span,
    /// At the range's larger bound only: the value's size at a glance, as short as the lane's digits allow.
    Bound,
}

impl DigitsFrom {
    /// Its name in a menu: "range span", "larger bound".
    pub fn name(self) -> &'static str {
        match self {
            Self::Span | Self::Unknown(_) => "range span",
            Self::Bound => "larger bound",
        }
    }
}

/// How wide a lane writes its numbers (TL-157), saved per lane ([crate::LaneDef::width]).
///
/// Every number takes the room of the range's bound of the larger magnitude, with a place for the sign: a value that
/// changes at the cursor keeps its digits in place, and the lane's labels line up. A value past the bound takes the room
/// it needs. What is set is what fills the integer digits a value does not use.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default), ww_repr = u4)]
pub enum NumberWidth {
    /// Figure spaces: on ±50 V, "\u{2007}\u{2007}5.00 V" and "−12.30 V".
    #[default]
    Natural,
    /// What the padding says; with [Padding::FigureSpace] as [Self::Natural].
    Fixed {
        /// What fills the integer digits a value does not use.
        padding: Padding,
    },
}

impl NumberWidth {
    /// Its name in a menu: "spaces", "zeros".
    pub fn name(self) -> &'static str {
        match self {
            Self::Fixed { padding: Padding::Zeros } => "zeros",
            _ => "spaces",
        }
    }
}

/// What fills the integer digits a number does not use (TL-157).
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default), ww_repr = u4)]
pub enum Padding {
    /// Figure spaces (U+2007), as wide as a digit, before the sign: "\u{2007}\u{2007}−5.00".
    #[default]
    FigureSpace,
    /// Zeros after the sign: "−005.00".
    Zeros,
}

/// A figure space: as wide as a digit in a font with tabular digits.
pub const FIGURE_SPACE: char = exact_units::format::FIGURE_SPACE;

impl Round {
    /// The power of ten of its leading digit: 2 for 250, −1 for 0.12; None for zero.
    pub(super) fn decade(self) -> Option<i32> {
        let m = self.mantissa.unsigned_abs();
        (m != 0).then(|| self.exp10.saturating_add_unsigned(m.ilog10()))
    }

    /// The exponent of the smallest power of ten at or above its magnitude: 3 for 250, 2 for 100; None for zero.
    fn decade_above(self) -> Option<i32> {
        let m = self.mantissa.unsigned_abs();
        let e = self.decade()?;
        Some(if m == 10u64.pow(m.ilog10()) { e } else { e.saturating_add(1) })
    }

    /// Its value for exact_units: the exact fraction, or the nearest `f64` past what a fraction holds.
    pub(crate) fn exact(self) -> Value {
        Fraction::pow10(self.exp10)
            .checked_mul_int(i128::from(self.mantissa))
            .map_or_else(|| Value::from(self.value()), Value::Exact)
    }
}

/// The exponent of the smallest power of ten at or above `x > 0`, within [ROUND_SLACK].
fn decade_up(x: f64) -> Option<i32> {
    round_up_of(x, &[10]).map(|r| r.exp10 + 1)
}

/// The exponent of the largest power of ten at or below `x > 0`, within [ROUND_SLACK].
fn decade_down(x: f64) -> Option<i32> {
    let e = decade_up(x)?;
    let r = Round { mantissa: 1, exp10: e };
    Some(if r.value() > x * (1.0 + ROUND_SLACK) { e - 1 } else { e })
}

/// The floor of a log axis whose top decade is `top` and whose smallest magnitude lies in decade `near`: 1 to
/// [LOG_DECADES_MAX] decades under the top, the most where no smallest magnitude is known.
fn log_floor(top: i32, near: Option<i32>) -> i32 {
    near.unwrap_or(top - LOG_DECADES_MAX).clamp(top - LOG_DECADES_MAX, top - 1)
}

/// The data a series lane's axis is found from: the lowest and highest value per scale of the track, in the unit,
/// finite values only.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Extents {
    per_scale: Vec<(Magnitude, f64, f64)>,
}

impl Extents {
    /// Drops every scale's data, keeping the room.
    pub fn clear(&mut self) {
        self.per_scale.clear();
    }

    /// Takes values from `lo` to `hi` of samples at `scale`; an empty or not finite span is left out.
    pub fn add(&mut self, scale: Magnitude, lo: f64, hi: f64) {
        if !(lo <= hi && lo.is_finite() && hi.is_finite()) {
            return;
        }
        match self.per_scale.iter_mut().find(|(m, ..)| *m == scale) {
            Some(e) => {
                e.1 = e.1.min(lo);
                e.2 = e.2.max(hi);
            }
            None => self.per_scale.push((scale, lo, hi)),
        }
    }

    /// Takes every scale's data of `other`: the data of two tracks drawn on one range (TRK-18).
    pub fn merge(&mut self, other: &Self) {
        for &(scale, lo, hi) in &other.per_scale {
            self.add(scale, lo, hi);
        }
    }

    /// The lowest and highest value over every scale; None without data.
    pub fn whole(&self) -> Option<(f64, f64)> {
        self.per_scale.iter().map(|&(_, a, b)| (a, b)).reduce(|(a, b), (c, d)| (a.min(c), b.max(d)))
    }

    /// The axis around the data, spaced by `scale`.
    pub fn axis(&self, scale: ValueScale) -> ValueAxis {
        match scale {
            ValueScale::Linear | ValueScale::Unknown(_) => {
                ValueAxis::linear(self.whole().map_or(ValueRange::UNIT, |(lo, hi)| ValueRange::around(lo, hi)))
            }
            ValueScale::Log => self.log_axis(),
        }
    }

    /// The axis from the lowest to the highest value of the data ([ValueRange::tight]), spaced by `scale`.
    pub fn tight_axis(&self, scale: ValueScale) -> ValueAxis {
        ValueAxis::over(self.whole().map_or(ValueRange::UNIT, |(lo, hi)| ValueRange::tight(lo, hi)), scale)
    }

    /// The log axis around the data: its top the decade at or above the largest magnitude, its floor the decade
    /// under the smallest magnitude away from zero any scale holds (its near bound where all its values lie on one
    /// side of zero, a tenth of its nearer bound where they cross zero), 1 to [LOG_DECADES_MAX] decades under the top.
    fn log_axis(&self) -> ValueAxis {
        let fallback = ValueAxis { range: ValueRange::UNIT, log_floor: Some(-1) };
        let Some((lo, hi)) = self.whole() else { return fallback };
        let Some(top) = decade_up(lo.abs().max(hi.abs())) else {
            return fallback;
        };
        let near = self.per_scale.iter().filter_map(|&(_, a, b)| match (a > 0.0, b < 0.0) {
            (true, _) => decade_down(a),
            (_, true) => decade_down(-b),
            _ => decade_down(a.abs().min(b.abs())).map(|e| e - 1),
        });
        let floor = log_floor(top, near.min());
        let bound = |v: f64, up: bool| -> Round {
            let m = v.abs();
            if m == 0.0 {
                return Round::ZERO;
            }
            let e = if up {
                decade_up(m.max(10f64.powi(floor)))
            } else {
                decade_down(m).filter(|&e| e >= floor)
            };
            match e {
                None => Round::ZERO,
                Some(e) => Round { mantissa: if v < 0.0 { -1 } else { 1 }, exp10: e },
            }
        };
        // a bound away from zero rounds outward, one toward zero inward, and a bound inside the floor is zero
        let lo_b = if lo < 0.0 { bound(lo, true) } else { bound(lo, false) };
        let hi_b = if hi > 0.0 { bound(hi, true) } else { bound(hi, false) };
        if lo_b == hi_b {
            return ValueAxis {
                range: ValueRange {
                    lo: Round::ZERO.min_by_value(lo_b),
                    hi: Round::ZERO.max_by_value(hi_b),
                },
                log_floor: Some(floor),
            };
        }
        ValueAxis { range: ValueRange { lo: lo_b, hi: hi_b }, log_floor: Some(floor) }
    }
}

impl Round {
    /// The lower of the two by value.
    fn min_by_value(self, other: Self) -> Self {
        if other.value() < self.value() { other } else { self }
    }

    /// The higher of the two by value.
    fn max_by_value(self, other: Self) -> Self {
        if other.value() > self.value() { other } else { self }
    }
}

/// Where a value lies along a symmetric log axis with its linear part to `c`: `v / c` within it, else one more for
/// each decade past it, with the value's sign.
fn symlog(v: f64, c: f64) -> f64 {
    let m = v.abs();
    if m <= c { v / c } else { (1.0 + (m / c).log10()).copysign(v) }
}

/// The value [symlog] puts at `t`: its inverse.
fn symexp(t: f64, c: f64) -> f64 {
    let m = t.abs();
    if m <= 1.0 { t * c } else { (c * 10f64.powf(m - 1.0)).copysign(t) }
}

/// Where values fall across a lane: the axis between two points across.
///
/// The axis' bounds are parsed to `f64` once, when the map is made: [Self::across] runs per column and sample.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ValueMap {
    axis: ValueAxis,
    /// The range's bounds as `f64`.
    lo: f64,
    hi: f64,
    /// A log axis' floor as a value: its linear part's end.
    floor: Option<f64>,
    /// The bounds as spaced: the values on a linear axis, [symlog] on a log one.
    t_lo: f64,
    t_hi: f64,
    across_lo: f64,
    across_hi: f64,
}

impl ValueMap {
    /// The map of `axis` over a lane from `across0` to `across1`, `pad` points clear of each edge: higher values
    /// up a horizontal lane, to the right in a vertical one.
    pub fn new(axis: ValueAxis, (across0, across1): (f64, f64), pad: f64, o: Orientation) -> Self {
        let (a, b) = (across0 + pad, (across1 - pad).max(across0 + pad));
        let (across_lo, across_hi) = match o {
            Orientation::Horizontal => (b, a),
            Orientation::Vertical => (a, b),
        };
        let (lo, hi) = (axis.range.lo.value(), axis.range.hi.value());
        let floor = axis.log_floor.map(|e| Round { mantissa: 1, exp10: e }.value());
        let t = |v: f64| floor.map_or(v, |c| symlog(v, c));
        Self {
            axis,
            lo,
            hi,
            floor,
            t_lo: t(lo),
            t_hi: t(hi),
            across_lo,
            across_hi,
        }
    }

    /// The range drawn, or on its way there ([super::SeriesLane::ease_range]).
    pub fn range(&self) -> ValueRange {
        self.axis.range
    }

    /// The axis drawn.
    pub fn axis(&self) -> ValueAxis {
        self.axis
    }

    /// The range's bounds as the nearest `f64`s, lower first.
    pub fn bounds(&self) -> (f64, f64) {
        (self.lo, self.hi)
    }

    /// The lower bound's point across.
    pub fn across_lo(&self) -> f64 {
        self.across_lo
    }

    /// The upper bound's point across.
    pub fn across_hi(&self) -> f64 {
        self.across_hi
    }

    /// The point across of `v`.
    pub fn across(&self, v: f64) -> f64 {
        let t = self.spaced(v);
        self.across_lo + (t - self.t_lo) / (self.t_hi - self.t_lo) * (self.across_hi - self.across_lo)
    }

    /// A log axis' floor as a value.
    pub(super) fn floor(&self) -> Option<f64> {
        self.floor
    }

    /// `v` as the axis spaces it: itself on a linear axis, [symlog] on a log one.
    pub(super) fn spaced(&self, v: f64) -> f64 {
        self.floor.map_or(v, |c| symlog(v, c))
    }

    /// The bounds drawn, as spaced ([Self::spaced]).
    pub(super) fn spaced_bounds(&self) -> (f64, f64) {
        (self.t_lo, self.t_hi)
    }

    /// The map drawn over `lo` to `hi`, as spaced ([Self::spaced]), on its way to [Self::range] (TL-340).
    pub(super) fn spaced_over(self, (t_lo, t_hi): (f64, f64)) -> Self {
        Self { t_lo, t_hi, ..self }
    }

    /// The value at the point across `across`: [Self::across]'s inverse, past the range's bounds too (TL-207).
    pub fn value(&self, across: f64) -> f64 {
        let span = self.across_hi - self.across_lo;
        let f = if span == 0.0 { 0.0 } else { (across - self.across_lo) / span };
        let t = self.t_lo + f * (self.t_hi - self.t_lo);
        self.floor.map_or(t, |c| symexp(t, c))
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    thread_local! {
        /// Calls of [Round::value] on this test thread: each parses decimal text.
        pub(super) static PARSES: Cell<usize> = const { Cell::new(0) };
    }

    /// TL-67: a map parses its bounds when it is made, never per call.
    #[test]
    fn across_parses_no_bounds() {
        let range = ValueRange {
            lo: Round { mantissa: -12, exp10: -1 },
            hi: Round { mantissa: 25, exp10: 0 },
        };
        let map = ValueMap::new(ValueAxis::linear(range), (0.0, 72.0), 2.0, Orientation::Horizontal);
        let before = PARSES.with(Cell::get);
        let sum: f64 = (0..1000).map(|k| map.across(f64::from(k) / 100.0)).sum();
        assert!(sum.is_finite(), "points across are finite: {sum}");
        assert_eq!(PARSES.with(Cell::get), before, "across parsed a bound");
    }

    /// TL-207: a point across gives back the value it was placed from, on a linear and a symmetric log axis.
    #[test]
    fn value_inverts_across() {
        let range = ValueRange {
            lo: Round { mantissa: -1, exp10: 3 },
            hi: Round { mantissa: 1, exp10: 3 },
        };
        for log_floor in [None, Some(-1)] {
            let map = ValueMap::new(ValueAxis { range, log_floor }, (0.0, 100.0), 2.0, Orientation::Horizontal);
            for v in [-700.0, -0.05, 0.0, 0.3, 12.0, 990.0] {
                let back = map.value(map.across(v));
                assert!((back - v).abs() <= 1e-9 * v.abs().max(1.0), "{log_floor:?}: {v} came back {back}");
            }
        }
    }
}
