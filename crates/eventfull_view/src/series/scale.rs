//! A series' value axis: linear or logarithmic, bounds on round numbers around its data, written exactly, and the map
//! from a value to a point across its lane.
//!
//! A log axis is symmetric: values within its floor of zero, either side, are spaced linearly, and each decade past it
//! takes the same room. Zero, negative values and a meter's quiet stretch near zero all stay on the axis, on the side
//! of their sign; nothing is dropped or clamped. The floor is the decade under the smallest magnitude the data holds
//! away from zero (from each scale's own extent), and lies 1 to [LOG_DECADES_MAX] decades under the top.

use std::fmt::{self, Write as _};

use crate::time_text::{duration, long_time, seconds_per};
use exact_units::format::{Digits as Places, Format, Minus, NoUnit, Pad, Value};
use exact_units::{Fraction, Magnitude, Prefix};
use shrink_wrap::prelude::*;

use crate::axis::Orientation;
use crate::digits::StackText;
use crate::ruler::MINUS;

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

    /// As people read it, with a true minus sign: "12", "0.3", "−2500".
    pub fn text(self) -> String {
        self.shown().to_string()
    }

    /// [Self::text], written straight into a formatter: by exact_units, every digit, in no prefix.
    pub(crate) fn shown(self) -> impl fmt::Display {
        fmt::from_fn(move |f| write!(f, "{}", Format::new().minus(Minus::Sign).prefix(Prefix::Unit).value(self.exact(), &NoUnit)))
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

/// `format` for numbers up to `most` of `unit`: seconds of one and more take no prefix, as nobody reads "3.6 ks".
fn without_kilo(format: Format, unit: DisplayUnit<'_>, most: f64) -> Format {
    if seconds_per(unit.symbol()).is_some_and(|k| most * k >= 1.0) {
        format.prefix(Prefix::Unit)
    } else {
        format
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
            Some(_) => write!(f, "log {} to {}", round_shown(self.range.lo, unit), round_shown(self.range.hi, unit)),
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

/// A round bound with its unit: a power of ten in the prefix exact_units chooses ([decade_text]), any other exactly in
/// the unit itself.
fn round_shown(r: Round, unit: DisplayUnit<'_>) -> impl fmt::Display + '_ {
    let t = unit.tree();
    let format = Format::new().minus(Minus::Sign);
    let format = if r.mantissa.unsigned_abs() == 1 {
        format
    } else {
        format.prefix(Prefix::Unit)
    };
    fmt::from_fn(move |f| match long_time(r.value(), unit.symbol()) {
        Some(s) => write!(f, "{}", duration(s)),
        None => write!(f, "{}", format.value(r.exact(), &t)),
    })
}

/// Ten to `exp10` with `unit`, in the SI prefix exact_units chooses: "100 mA", "10 µA", "1 kV", "100 mm²".
///
/// Without a unit, or with one that takes no prefix ([super::takes_prefix], [DisplayUnit]), plain decimals from 0.001
/// to under a million, else a power of ten by thousands: "0.01 °", "1000 °", "1e−6 °", "100e−6".
pub fn decade_text<'u>(exp10: i32, unit: impl Into<DisplayUnit<'u>>) -> String {
    decade_shown(exp10, unit).to_string()
}

/// [decade_text], written straight into a formatter.
pub(crate) fn decade_shown<'u>(exp10: i32, unit: impl Into<DisplayUnit<'u>>) -> impl fmt::Display + 'u {
    let t = unit.into().tree();
    fmt::from_fn(move |f| write!(f, "{}", Format::new().minus(Minus::Sign).value(Fraction::pow10(exp10), &t)))
}

/// What one stored number is worth, with `unit`: a power of ten with its prefix ([decade_text]), else exactly; without
/// a unit as the cursor writes a sample.
pub fn worth_text<'u>(scale: Magnitude, unit: impl Into<DisplayUnit<'u>>) -> String {
    worth_shown(scale, unit).to_string()
}

/// [worth_text], written straight into a formatter.
pub(crate) fn worth_shown<'u>(scale: Magnitude, unit: impl Into<DisplayUnit<'u>>) -> impl fmt::Display + 'u {
    let unit = unit.into();
    fmt::from_fn(move |f| {
        let one = super::cursor::value_shown(ww_tape::Element::I32, 1.0, scale, unit.symbol(), Digits::DEFAULT.readout());
        if unit.is_empty() {
            return write!(f, "{one}");
        }
        let pow10 = |mut x: u128| {
            let mut e = 0;
            while x > 1 && x.is_multiple_of(10) {
                x /= 10;
                e += 1;
            }
            (x == 1).then_some(e)
        };
        match scale.to_ratio() {
            Some((1, d)) if let Some(e) = pow10(d) => write!(f, "{}", decade_shown(-e, unit)),
            Some((n, 1)) if let Some(e) = pow10(n) => write!(f, "{}", decade_shown(e, unit)),
            _ => write!(f, "{one}"),
        }
    })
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
/// Natural numbers take the room each value needs. Fixed numbers take the room of the range's bound of the larger
/// magnitude, with a slot for the sign: a value that changes at the cursor keeps its digits in place, and the lane's
/// labels line up. A value past the bound takes the room it needs.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default), ww_repr = u4)]
pub enum NumberWidth {
    /// As wide as each value needs: "5.00 V", "−12.30 V".
    #[default]
    Natural,
    /// As wide as the range's bound needs, with a sign slot: on ±50 V, " 5.00 V" and "−12.30 V" with figure spaces.
    Fixed {
        /// What fills the integer digits a value does not use.
        padding: Padding,
    },
}

impl NumberWidth {
    /// Its name in a menu: "natural", "fixed, spaces", "fixed, zeros".
    pub fn name(self) -> &'static str {
        match self {
            Self::Natural | Self::Unknown(_) => "natural",
            Self::Fixed { padding: Padding::Zeros } => "fixed, zeros",
            Self::Fixed { .. } => "fixed, spaces",
        }
    }
}

/// What fills the integer digits a fixed-width number does not use (TL-157).
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default), ww_repr = u4)]
pub enum Padding {
    /// Figure spaces (U+2007), as wide as a digit, before the sign: "\u{2007}\u{2007}−5.00".
    #[default]
    FigureSpace,
    /// Zeros after the sign: "−005.00".
    Zeros,
}

impl Padding {
    /// exact_units' padding of the same kind.
    fn pad(self) -> Pad {
        match self {
            Self::Zeros => Pad::Zero,
            Self::FigureSpace | Self::Unknown(_) => Pad::FigureSpace,
        }
    }
}

/// A figure space: as wide as a digit in a font with tabular digits.
pub const FIGURE_SPACE: char = exact_units::format::FIGURE_SPACE;

/// The width of a count's exact text in a lane (TL-157): the integer digits of the range's bound of the larger
/// magnitude, with a sign slot before them; the padding fills the digits a count does not use.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct CountWidth {
    /// Integer digits, 1 at the least.
    ints: usize,
    /// What fills those a count does not use.
    padding: Padding,
}

impl CountWidth {
    /// The width of counts over `range`, as `width` says; None for [NumberWidth::Natural].
    pub(crate) fn of_range(range: ValueRange, width: NumberWidth) -> Option<Self> {
        let NumberWidth::Fixed { padding } = width else { return None };
        let top = range.lo.decade().max(range.hi.decade());
        let ints = top.and_then(|e| usize::try_from(e + 1).ok()).unwrap_or(1).max(1);
        Some(Self { ints, padding })
    }

    /// Writes `number`, a count as written at its natural width, with or without a leading minus, at this width.
    fn pad(self, f: &mut impl fmt::Write, number: &str) -> fmt::Result {
        let (sign, digits) = match number.strip_prefix(MINUS).or_else(|| number.strip_prefix('-')) {
            Some(d) => (MINUS, d),
            None => (FIGURE_SPACE, number),
        };
        let ints = digits.find(|c: char| !c.is_ascii_digit()).unwrap_or(digits.len());
        let pad = self.ints.saturating_sub(ints);
        let fill = match self.padding {
            Padding::Zeros => {
                f.write_char(sign)?;
                '0'
            }
            Padding::FigureSpace | Padding::Unknown(_) => FIGURE_SPACE,
        };
        for _ in 0..pad {
            f.write_char(fill)?;
        }
        if fill == FIGURE_SPACE {
            f.write_char(sign)?;
        }
        f.write_str(digits)
    }

    /// `number` as [Self::pad] writes it, or at its natural width with no width given or past the room on the stack.
    pub(crate) fn shown(w: Option<Self>, number: impl fmt::Display) -> impl fmt::Display {
        fmt::from_fn(move |f| {
            let mut t = StackText::<64>::new();
            match w {
                Some(w) if write!(t, "{number}").is_ok() => w.pad(f, t.as_str()),
                _ => write!(f, "{number}"),
            }
        })
    }
}

/// How a lane writes its values: exact_units' format fixed over the lane's range, one SI prefix for the whole lane,
/// a fixed count of decimals and, where it is fixed, a width (TL-45, TL-157).
///
/// exact_units chooses the prefix and the decimals from the larger magnitude of the range's bounds, with the
/// significant digits asked for there ([Digits]). A value read at the cursor then keeps its width as it changes: with
/// 3 digits, on a range of ±1 m/s, "0.70 m/s" and "0.71 m/s"; on ±800 mm/s, "700 mm/s"; on 0 to 1 mm, "0.12 mm".
/// A number whose leading digit lies outside 0.001 to under a million in that prefix, a unit's or none, carries a
/// power of ten by thousands after its digits: "0.561", "561e−9", "45.6e−9 °".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LaneDigits {
    format: Format,
}

impl LaneDigits {
    /// The format of `digits` significant digits with a true minus sign, at `width`.
    fn base(digits: Places, width: NumberWidth) -> Format {
        let format = Format::new().minus(Minus::Sign).digits(digits);
        match width {
            NumberWidth::Fixed { padding } => format.width(0, padding.pad()),
            NumberWidth::Natural | NumberWidth::Unknown(_) => format,
        }
    }

    /// The digits of a lane over `range` writing `digits` significant digits, with `unit` or none: from its bound of
    /// the larger magnitude; a range of zeros as values near 1.
    pub fn of_range<'u>(range: ValueRange, digits: u8, unit: impl Into<DisplayUnit<'u>>) -> Self {
        Self::of_lane(range, (digits, DigitsFrom::Bound), unit)
    }

    /// The digits of a lane over `range` writing `digits` significant digits, with `unit` or none, counted as `from`
    /// says: the prefix of [Self::of_range]; its decimals, or those of `digits` over the range's span where they are
    /// more ([DigitsFrom::Span]).
    pub fn of_lane<'u>(range: ValueRange, digits: (u8, DigitsFrom), unit: impl Into<DisplayUnit<'u>>) -> Self {
        Self::of_lane_at(range, digits, unit, NumberWidth::Natural)
    }

    /// [Self::of_lane] at `width` (TL-157): a fixed width takes the integer digits of the range's larger bound in the
    /// lane's prefix and a slot for the sign.
    pub fn of_lane_at<'u>(
        range: ValueRange,
        (digits, from): (u8, DigitsFrom),
        unit: impl Into<DisplayUnit<'u>>,
        width: NumberWidth,
    ) -> Self {
        let unit = unit.into();
        let t = unit.tree();
        let (lo, hi) = (range.lo.exact(), range.hi.exact());
        let most = range.lo.value().abs().max(range.hi.value().abs());
        let format = without_kilo(Self::base(Places::significant(digits), width), unit, most);
        let span = match (lo, hi) {
            (Value::Exact(lo), Value::Exact(hi)) => hi.checked_sub(lo),
            _ => None,
        };
        Self {
            format: match (from, span) {
                (DigitsFrom::Bound, _) | (_, None) => format.over(&t, lo, hi),
                (_, Some(span)) => format.over_step(&t, lo, hi, span),
            },
        }
    }

    /// The digits of a lane over `range` writing its round bounds and counts exactly, in no prefix and without a
    /// power of ten, at `width`: a lane without a unit's value ticks.
    pub(crate) fn exact_at(range: ValueRange, width: NumberWidth) -> Self {
        let format = Self::base(Places::Decimals(0), width).prefix(Prefix::Unit);
        Self { format: format.over(&NoUnit, range.lo.exact(), range.hi.exact()) }
    }

    /// The digits of values near `v` writing `digits` significant digits, with `unit` or none: for a log axis or a
    /// decoded field, whose values span decades; zero and a value that is not finite as values near 1.
    pub fn of_value<'u>(v: f64, digits: u8, unit: impl Into<DisplayUnit<'u>>) -> Self {
        let unit = unit.into();
        let format = without_kilo(Self::base(Places::significant(digits), NumberWidth::Natural), unit, v.abs());
        Self { format: format.over(&unit.tree(), v, v) }
    }

    /// [Self::of_value]'s digits with no decimal finer than the leading digit of `step`, a value's resolution in
    /// `unit` (TL-173).
    pub(crate) fn no_finer<'u>(self, step: f64, unit: impl Into<DisplayUnit<'u>>) -> Self {
        let Some(k) = self.format.fixed_prefix().and_then(|p| p.pow10()) else {
            return self;
        };
        if !(step.is_finite() && step > 0.0) {
            return self;
        }
        let t = unit.into().tree();
        #[expect(clippy::cast_possible_truncation, reason = "the decimal exponent of a finite f64")]
        let place = (step * (1.0 + ROUND_SLACK)).log10().floor() as i32;
        let most = i32::from(k) + self.format.exponent_for(0.0, &t) - place;
        let most = u8::try_from(most.max(0)).unwrap_or(u8::MAX);
        if usize::from(most) >= self.decimals() {
            return self;
        }
        Self { format: self.format.digits(Places::Decimals(most)) }
    }

    /// A zero without decimals, in the prefix that values near `usual` take with `digits` significant digits: "0 mm"
    /// (TL-173).
    pub(crate) fn zero_near<'u>(usual: f64, digits: u8, unit: impl Into<DisplayUnit<'u>>) -> Self {
        let unit = unit.into();
        let prefix = Self::of_value(usual, digits, unit).format.fixed_prefix().unwrap_or(Prefix::Unit);
        let format = Self::base(Places::Decimals(0), NumberWidth::Natural).prefix(prefix);
        Self { format: format.over(&unit.tree(), 0.0, 0.0) }
    }

    /// Without a prefix or a power of ten, with `decimals` after the point.
    pub fn plain(decimals: u8) -> Self {
        Self {
            format: Self::base(Places::Decimals(decimals), NumberWidth::Natural).over(&NoUnit, 0.0, 0.0),
        }
    }

    /// The power of ten written after the digits: −9 for "561e−9", 0 for none.
    pub fn exponent(self) -> i32 {
        self.format.exponent_for(0.0, &NoUnit)
    }

    /// The decimals after the point.
    ///
    /// # Panics
    ///
    /// Only on a broken invariant of this type: every constructor fixes the format with a count of decimals.
    pub fn decimals(self) -> usize {
        usize::from(self.format.decimals().expect("a lane's format is fixed with a count of decimals"))
    }

    /// `v` with `unit`, in the prefix, the decimals and the power of ten of the lane: "700 mm/s", "−0.12 mm"; without a
    /// unit "0.561", "561e−9"; NaN and infinities by name. On a lane of a fixed width, at that width: on ±50 V,
    /// "\u{2007}\u{2007}5.00 V" and "−12.30 V".
    pub fn value_text<'u>(self, v: f64, unit: impl Into<DisplayUnit<'u>>) -> String {
        self.value_shown(v, unit).to_string()
    }

    /// [Self::value_text], written straight into a formatter.
    pub(crate) fn value_shown<'u>(self, v: f64, unit: impl Into<DisplayUnit<'u>>) -> impl fmt::Display + 'u {
        let unit = unit.into();
        let t = unit.tree();
        fmt::from_fn(move |f| match long_time(v, unit.symbol()) {
            Some(s) => write!(f, "{}", duration(s)),
            None => write!(f, "{}", self.format.value(v, &t)),
        })
    }

    /// `v` as [Self::value_text] writes it, without the unit: for a column under a head with the unit
    /// ([Self::unit_alone]).
    pub(crate) fn number_shown<'u>(self, v: f64, unit: impl Into<DisplayUnit<'u>>) -> impl fmt::Display + 'u {
        let t = unit.into().tree();
        fmt::from_fn(move |f| write!(f, "{}", self.format.number(v, &t)))
    }

    /// The round number `r` in the lane's prefix and width, exactly, without a unit: on a lane in mm, 0.25 m is "250".
    pub(crate) fn round_shown<'u>(self, r: Round, unit: impl Into<DisplayUnit<'u>>) -> impl fmt::Display + 'u {
        let t = unit.into().tree();
        fmt::from_fn(move |f| write!(f, "{}", self.format.digits(Places::All).number(r.exact(), &t)))
    }

    /// `unit` with the lane's prefix after a space, as exact_units writes it: " mm/s"; nothing without a unit.
    pub(crate) fn unit_shown(self, unit: DisplayUnit<'_>) -> impl fmt::Display + '_ {
        fmt::from_fn(move |f| {
            if unit.is_empty() {
                Ok(())
            } else {
                write!(f, " {}", self.unit_alone(unit))
            }
        })
    }

    /// `unit` with the lane's prefix, without a space before it, as exact_units writes it: "mm²", for a column of
    /// numbers; nothing without a unit.
    pub(crate) fn unit_alone(self, unit: DisplayUnit<'_>) -> impl fmt::Display + '_ {
        fmt::from_fn(move |f| write!(f, "{}", self.format.unit(&unit.tree())))
    }
}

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

    /// The range drawn.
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
        let t = self.floor.map_or(v, |c| symlog(v, c));
        self.across_lo + (t - self.t_lo) / (self.t_hi - self.t_lo) * (self.across_hi - self.across_lo)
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

    /// A range from the round numbers `lo` and `hi`, each digits and a power of ten.
    fn range(lo: (i64, i32), hi: (i64, i32)) -> ValueRange {
        ValueRange {
            lo: Round { mantissa: lo.0, exp10: lo.1 },
            hi: Round { mantissa: hi.0, exp10: hi.1 },
        }
    }

    /// TL-45: a lane picks one prefix from its larger bound and writes its digits there, 3 by default.
    #[test]
    fn a_lane_writes_values_in_one_prefix_and_steady_digits() {
        let three = Digits::DEFAULT.get();
        // ±800 mm/s: millimetres, no decimals
        let mm = LaneDigits::of_range(range((-8, -1), (8, -1)), three, "m/s");
        assert_eq!((mm.unit_alone("m/s".into()).to_string(), mm.decimals()), ("mm/s".to_owned(), 0));
        assert_eq!(mm.value_text(0.7, "m/s"), "700 mm/s");
        assert_eq!(mm.value_text(0.701_234, "m/s"), "701 mm/s");
        assert_eq!(mm.value_text(-0.000_2, "m/s"), "0 mm/s", "a zero has no sign");
        assert_eq!(mm.value_text(-0.0123, "m/s"), "\u{2212}12 mm/s");
        assert_eq!(mm.value_text(f64::NAN, "m/s"), "NaN m/s", "a name in the unit itself");
        // ±1 m/s: no prefix, two decimals
        let one = LaneDigits::of_range(range((-10, -1), (10, -1)), three, "m/s");
        assert_eq!(one.value_text(0.7, "m/s"), "0.70 m/s");
        assert_eq!(one.value_text(0.712_9, "m/s"), "0.71 m/s");
        // the readout, one digit more
        let readout = LaneDigits::of_range(range((-10, -1), (10, -1)), Digits::DEFAULT.readout(), "m/s");
        assert_eq!(readout.value_text(0.712_9, "m/s"), "0.713 m/s");
    }

    /// TL-45: the digits are a lane's setting: from [Digits::MIN] to [Digits::MAX], 3 unless set, the readout one
    /// more.
    #[test]
    fn the_digits_default_to_three_and_the_readout_to_four() {
        assert_eq!((Digits::default().get(), Digits::default().readout()), (3, 4));
        assert_eq!(Digits::new(0), None);
        assert_eq!(Digits::new(Digits::MAX + 1), None);
        assert_eq!(Digits::new(1).and_then(Digits::fewer), None);
        assert_eq!(Digits::new(Digits::MAX).and_then(Digits::more), None);
        assert_eq!(Digits::DEFAULT.more().map(Digits::get), Some(4));
        // ±12 A with 5 digits: 0.001 A steps, the readout 0.0001 A
        let five = Digits::new(5).expect("in range");
        let d = LaneDigits::of_range(range((-12, 0), (12, 0)), five.get(), "A");
        assert_eq!(d.value_text(4.371_234, "A"), "4.371 A");
        let r = LaneDigits::of_range(range((-12, 0), (12, 0)), five.readout(), "A");
        assert_eq!(r.value_text(4.371_234, "A"), "4.3712 A");
    }

    /// TL-45: a lane without a unit writes plain decimals from 0.001 to under a million, else a power of ten by
    /// thousands, with as many digits as one with a unit.
    #[test]
    fn a_lane_without_a_unit_rounds_its_values_too() {
        let unit = LaneDigits::of_range(range((0, 0), (1, 0)), 4, "");
        assert_eq!(unit.value_text(0.561_033_4, ""), "0.561");
        assert_eq!(unit.value_text(-0.000_02, ""), "0.000", "a zero has no sign");
        assert_eq!(unit.value_text(f64::INFINITY, ""), "inf");
        let tiny = LaneDigits::of_range(range((-5, -7), (5, -7)), 4, "");
        assert_eq!((tiny.exponent(), tiny.decimals()), (-9, 1));
        assert_eq!(tiny.value_text(-4.012_3e-7, ""), "\u{2212}401.2e\u{2212}9");
        assert_eq!(LaneDigits::of_range(range((0, 0), (25, 5)), 3, "").value_text(1_234_567.0, ""), "1.23e6");
        assert_eq!(LaneDigits::of_range(range((0, 0), (25, 3)), 3, "").value_text(1234.6, ""), "1235");
        assert_eq!(LaneDigits::of_value(0.012_345, 3, "").value_text(0.012_345, ""), "0.0123");
    }

    /// TL-45: a narrow range far from zero counts its decimals over its span unless the lane counts them at the bound;
    /// a range through zero, or wider than its bounds, reads the same either way. The prefix stays the bound's.
    #[test]
    fn a_narrow_range_counts_its_digits_over_its_span() {
        let offset = range((10_001, -1), (10_003, -1));
        let of = |r, from, unit| LaneDigits::of_lane(r, (3, from), unit);
        assert_eq!(of(offset, DigitsFrom::Bound, "").value_text(1000.2344, ""), "1000");
        assert_eq!(of(offset, DigitsFrom::Span, "").value_text(1000.2344, ""), "1000.234");
        assert_eq!(
            of(offset, DigitsFrom::Span, "V").value_text(1000.2344, "V"),
            "1.000234 kV",
            "kilovolts from the bound"
        );
        assert_eq!(DigitsFrom::default(), DigitsFrom::Span);
        for wide in [
            range((-12, 0), (12, 0)),
            range((0, 0), (5, 0)),
            range((-8, -1), (8, -1)),
            range((0, 0), (0, 0)),
        ] {
            assert_eq!(of(wide, DigitsFrom::Span, "A"), of(wide, DigitsFrom::Bound, "A"), "{wide:?}");
        }
        let point = range((5, 0), (5, 0));
        assert_eq!(of(point, DigitsFrom::Span, ""), of(point, DigitsFrom::Bound, ""), "no span");
    }

    /// TL-45: the larger bound picks the prefix, angles and every other unit alike; a range of zeros reads as near 1.
    #[test]
    fn the_larger_bound_picks_the_prefix() {
        let of = |lo, hi, unit| LaneDigits::of_range(range(lo, hi), 3, unit);
        assert_eq!(of((0, 0), (1, -3), "m").value_text(0.000_123, "m"), "0.12 mm");
        assert_eq!(of((-25, -3), (25, -3), "rad").value_text(0.012_34, "rad"), "12.3 mrad");
        assert_eq!(of((0, 0), (15, 2), "Hz").value_text(1234.0, "Hz"), "1.23 kHz");
        assert_eq!(of((0, 0), (0, 0), "V").value_text(0.5, "V"), "0.50 V");
        // a log axis: each value in its own prefix
        assert_eq!(LaneDigits::of_value(0.000_045_6, 3, "A").value_text(0.000_045_6, "A"), "45.6 \u{b5}A");
        assert_eq!(LaneDigits::of_value(0.0, 3, "A").value_text(0.0, "A"), "0.00 A");
    }

    /// TL-45: degrees, standard gravity and percent take no prefix, never "−23.9 n°" or "242 mg": a lane writes plain
    /// decimals from 0.001 to under a million, else a power of ten by thousands after the digits, as without a unit.
    #[test]
    fn a_unit_without_prefixes_writes_plain_decimals() {
        let of = |lo, hi, digits, unit| LaneDigits::of_range(range(lo, hi), digits, unit);
        // a slip angle of noise: ±100 n° in thousandths of a millionth of a degree
        let noise = of((-1, -7), (1, -7), 4, "\u{b0}");
        assert_eq!((noise.exponent(), noise.decimals()), (-9, 1));
        assert_eq!(noise.value_text(-23.9e-9, "\u{b0}"), "\u{2212}23.9e\u{2212}9 \u{b0}");
        assert_eq!(noise.value_text(-0.000_012_34, "\u{b0}"), "\u{2212}12340.0e\u{2212}9 \u{b0}");
        assert_eq!(of((-25, 0), (25, 0), 4, "\u{b0}").value_text(-23.94, "\u{b0}"), "\u{2212}23.94 \u{b0}");
        assert_eq!(of((-5, -1), (5, -1), 3, "g").value_text(0.2424, "g"), "0.242 g");
        assert_eq!(of((0, 0), (15, 2), 3, "%").value_text(1234.0, "%"), "1234 %");
        assert_eq!(of((0, 0), (1, 0), 3, "\u{b0}/s").value_text(0.5, "\u{b0}/s"), "0.50 \u{b0}/s");
        // over a narrow span too
        let span = LaneDigits::of_lane(range((10_000_001, -7), (10_000_002, -7)), (3, DigitsFrom::Span), "\u{b0}");
        assert_eq!(span.value_text(1.000_000_15, "\u{b0}"), "1.000000150 \u{b0}");
        assert_eq!(LaneDigits::of_value(4.56e-8, 3, "\u{b0}").value_text(4.56e-8, "\u{b0}"), "45.6e\u{2212}9 \u{b0}");
        // ticks and ranges: exact, without a prefix
        assert_eq!(decade_text(-9, "\u{b0}"), "1e\u{2212}9 \u{b0}");
        assert_eq!(decade_text(-2, "g"), "0.01 g");
        assert_eq!(decade_text(3, "\u{b0}"), "1000 \u{b0}");
        assert_eq!(range((-1, -7), (1, -7)).text("\u{b0}"), "\u{b1}100e\u{2212}9 \u{b0}");
        // a unit that takes them still does
        assert_eq!(of((-5, -1), (5, -1), 3, "m/s\u{b2}").value_text(0.2424, "m/s\u{b2}"), "242 mm/s\u{b2}");
    }

    /// TL-157: a fixed-width number takes the integer digits of the range's larger bound in the lane's prefix and a
    /// sign slot, padded with figure spaces before the sign or zeros after it; a value past the bound takes the room it
    /// needs, nothing cut.
    #[test]
    fn a_fixed_width_number_keeps_its_digits_in_place() {
        const F: char = FIGURE_SPACE;
        // ±50 V with 4 digits: two decimals, two integer digits
        let r = range((-5, 1), (5, 1));
        let at = |padding| LaneDigits::of_lane_at(r, (4, DigitsFrom::Bound), "V", NumberWidth::Fixed { padding });
        let (spaces, zeros) = (at(Padding::FigureSpace), at(Padding::Zeros));
        assert_eq!(spaces.value_text(5.0, "V").chars().count(), 2 + 1 + 3 + 2, "two integer digits and a sign slot");
        let natural = LaneDigits::of_lane_at(r, (4, DigitsFrom::Bound), "V", NumberWidth::Natural);
        assert_eq!(natural, LaneDigits::of_range(r, 4, "V"), "natural: no width");
        let t = |v, w: LaneDigits| w.value_text(v, "V");
        assert_eq!(t(5.0, spaces), format!("{F}{F}5.00 V"));
        assert_eq!(t(-5.0, spaces), format!("{F}\u{2212}5.00 V"));
        assert_eq!(t(12.3, spaces), format!("{F}12.30 V"));
        assert_eq!(t(-12.3, spaces), "\u{2212}12.30 V");
        assert_eq!(t(-0.001, spaces), format!("{F}{F}0.00 V"), "a zero has no sign, its slot kept");
        assert_eq!(t(5.0, zeros), format!("{F}05.00 V"));
        assert_eq!(t(-5.0, zeros), "\u{2212}05.00 V");
        assert_eq!(t(0.0, zeros), format!("{F}00.00 V"));
        for v in [-50.0, -9.99, -0.004, 0.0, 3.0, 49.99] {
            assert_eq!(t(v, spaces).chars().count(), 8, "one width within the bound: {v}");
            assert_eq!(t(v, zeros).chars().count(), 8, "one width within the bound: {v}");
        }
    }

    /// TL-157: past its bound a fixed-width number takes the room it needs; a name keeps its natural width; a small
    /// value keeps the bound's prefix; the value ticks' round bounds are padded the same way.
    #[test]
    fn a_fixed_width_number_past_its_bound_takes_its_room() {
        const F: char = FIGURE_SPACE;
        let r = range((-5, 1), (5, 1));
        let at = |padding| LaneDigits::of_lane_at(r, (4, DigitsFrom::Bound), "V", NumberWidth::Fixed { padding });
        let (spaces, zeros) = (at(Padding::FigureSpace), at(Padding::Zeros));
        let t = |v, w: LaneDigits| w.value_text(v, "V");
        assert_eq!(t(123.4, spaces), format!("{F}123.40 V"));
        assert_eq!(t(-123.4, zeros), "\u{2212}123.40 V");
        assert_eq!(t(f64::NAN, spaces), "NaN V", "a name at its natural width");
        // one prefix from the bound: ±800 mm/s keeps millimetres for a small value
        let mm_range = range((-8, -1), (8, -1));
        let fixed = NumberWidth::Fixed { padding: Padding::FigureSpace };
        let mm = LaneDigits::of_lane_at(mm_range, (3, DigitsFrom::Bound), "m/s", fixed);
        assert_eq!(mm.value_text(0.007, "m/s"), format!("{F}{F}{F}7 mm/s"));
        // the round bounds of the value ticks
        let natural = LaneDigits::of_range(r, 4, "V");
        assert_eq!(spaces.round_shown(r.lo, "V").to_string(), "\u{2212}50");
        assert_eq!(zeros.round_shown(Round { mantissa: 5, exp10: 0 }, "V").to_string(), format!("{F}05"));
        assert_eq!(natural.round_shown(Round { mantissa: 5, exp10: 0 }, "V").to_string(), "5");
    }

    /// TL-45: a range's bounds are written exactly, in its prefix; without a unit as plain decimals.
    #[test]
    fn a_range_is_written_in_its_prefix() {
        assert_eq!(range((-25, -5), (25, -5)).text("m"), "\u{b1}250 \u{b5}m");
        assert_eq!(range((0, 0), (15, -4)).text("m"), "0 to 1.5 mm");
        assert_eq!(range((-12, 0), (12, 0)).text("A"), "\u{b1}12 A");
        assert_eq!(range((-3, 0), (9, 0)).text(""), "\u{2212}3 to 9");
    }

    /// TL-45: a prefix on a unit with a power takes the power too: 6.13e−5 m³ is "61.30 cm³", not "61.30 µm³", and
    /// 7.401e−4 m² "740.1 mm²", not "740.1 µm²". Of two prefixes that put the leading digit from 1 to 999, the one
    /// by thousands; where none does, the closest, and on a tie the fraction.
    #[test]
    fn a_prefix_on_a_power_takes_the_power() {
        let cases: [(f64, &str, &str, &str); 23] = [
            (61.3e-6, "m\u{b3}", "61.30 cm\u{b3}", "not µm³"),
            (740.1e-6, "m\u{b2}", "740.1 mm\u{b2}", "not µm²"),
            (-740.1e-6, "m\u{b2}", "\u{2212}740.1 mm\u{b2}", "negative"),
            (-61.3e-6, "m\u{b3}", "\u{2212}61.30 cm\u{b3}", "negative"),
            (0.0, "m\u{b3}", "0.000 m\u{b3}", "zero"),
            (0.0, "m\u{b2}", "0.000 m\u{b2}", "zero"),
            (2.5e-3, "m\u{b2}", "25.00 cm\u{b2}", "centi where no prefix by thousands fits"),
            (4.2e-9, "m\u{b3}", "4.200 mm\u{b3}", ""),
            (3.2e6, "m\u{b2}", "3.200 km\u{b2}", ""),
            (0.5, "m\u{b2}", "0.5000 m\u{b2}", "the fraction, not 5000 cm²"),
            (5e-3, "m\u{b3}", "5000 cm\u{b3}", "closer than 0.005 m³"),
            (3e-12, "m^2", "3.000 \u{b5}m\u{b2}", "an ASCII power, written as exact_units writes it"),
            (2000.0, "m\u{207b}\u{b9}", "2.000 mm\u{207b}\u{b9}", "(mm)⁻¹ is 1000 m⁻¹"),
            // a power of a unit other than the metre takes the prefixes by thousands only: (µV)² is 1e−12 V²
            (4e-12, "V\u{b2}/Hz", "4.000 \u{b5}V\u{b2}/Hz", ""),
            (4e-4, "V\u{b2}", "400.0 mV\u{b2}", ""),
            // compound units: the prefix on the first factor, its power applied
            (3e-6, "m\u{b2}/s", "3.000 mm\u{b2}/s", ""),
            (61.3e-6, "m\u{b3}/s", "61.30 cm\u{b3}/s", ""),
            (0.0125, "m/s\u{b2}", "12.50 mm/s\u{b2}", "a power after the first factor changes nothing"),
            (0.0125, "N\u{b7}m", "12.50 mN\u{b7}m", ""),
            (0.0125, "kg\u{b7}m\u{b2}", "0.01250 kg\u{b7}m\u{b2}", "a kilogram takes no second prefix"),
            (0.7, "m/s", "700.0 mm/s", "a power of 1 as before"),
            (0.07, "m", "70.00 mm", "no centi on the metre itself"),
            (1.5e-5, "m", "15.00 \u{b5}m", ""),
        ];
        for (v, unit, want, why) in cases {
            let got = LaneDigits::of_value(v, Digits::DEFAULT.readout(), unit).value_text(v, unit);
            assert_eq!(got, want, "{v} {unit}: {why}");
        }
    }

    /// TL-45: the round numbers of a log axis' ticks and of what a stored number is worth take the power the same way.
    #[test]
    fn a_round_number_on_a_power_takes_the_power() {
        let cases: [(i32, &str, &str); 10] = [
            (-6, "m\u{b2}", "1 mm\u{b2}"),
            (-4, "m\u{b2}", "100 mm\u{b2}"),
            (-3, "m\u{b2}", "10 cm\u{b2}"),
            (6, "m\u{b2}", "1 km\u{b2}"),
            (-6, "m\u{b3}", "1 cm\u{b3}"),
            (-9, "m\u{b3}", "1 mm\u{b3}"),
            (-5, "m\u{b3}", "10 cm\u{b3}"),
            (-1, "m\u{b2}", "0.1 m\u{b2}"),
            (-3, "m", "1 mm"),
            (-2, "m", "10 mm"),
        ];
        for (e, unit, want) in cases {
            assert_eq!(decade_text(e, unit), want, "10^{e} {unit}");
        }
    }

    /// TL-45, TL-157: a lane in a unit with a power picks one prefix the same way, from its larger bound; its range
    /// text and fixed-width numbers take it.
    #[test]
    fn a_lane_in_a_power_picks_its_prefix_by_the_power() {
        const F: char = FIGURE_SPACE;
        let r = range((-5, -4), (5, -4));
        assert_eq!(r.text("m\u{b2}"), "\u{b1}500 mm\u{b2}");
        assert_eq!(range((0, 0), (8, -5)).text("m\u{b3}"), "0 to 80 cm\u{b3}");
        let d = LaneDigits::of_range(r, 3, "m\u{b2}");
        assert_eq!((d.unit_alone("m\u{b2}".into()).to_string(), d.decimals()), ("mm\u{b2}".to_owned(), 0));
        let fixed = NumberWidth::Fixed { padding: Padding::FigureSpace };
        let w = LaneDigits::of_lane_at(r, (3, DigitsFrom::Bound), "m\u{b2}", fixed);
        assert_eq!(w.value_text(-7.4e-5, "m\u{b2}"), format!("{F}\u{2212}74 mm\u{b2}"), "three integer digits");
        assert_eq!(w.value_text(4.0e-4, "m\u{b2}"), format!("{F}400 mm\u{b2}"));
        assert_eq!(w.round_shown(r.hi, "m\u{b2}").to_string(), format!("{F}500"));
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
