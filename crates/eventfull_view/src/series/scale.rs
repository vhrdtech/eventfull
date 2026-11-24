//! A series' value axis: linear or logarithmic, bounds on round numbers around its data, written exactly, and the map
//! from a value to a point across its lane.
//!
//! A log axis is symmetric: values within its floor of zero, either side, are spaced linearly, and each decade past it
//! takes the same room. Zero, negative values and a meter's quiet stretch near zero all stay on the axis, on the side
//! of their sign; nothing is dropped or clamped. The floor is the decade under the smallest magnitude the data holds
//! away from zero (from each scale's own extent), and lies 1 to [LOG_DECADES_MAX] decades under the top.

use std::fmt::{self, Write as _};

use exact_units::Magnitude;
use shrink_wrap::prelude::*;

use crate::axis::Orientation;
use crate::digits::{MinusSign, StackText};
use crate::ruler::MINUS;

/// Mantissas of a round bound, in tenths: 1, 1.2, 1.5, 2, 2.5, 3, 4, 5, 6, 8 and 10 times a power of ten.
pub const ROUND_TENTHS: [i64; 11] = [10, 12, 15, 20, 25, 30, 40, 50, 60, 80, 100];
/// Mantissas of a round step between bounds, in tenths: 1, 2, 2.5 and 5 times a power of ten.
const STEP_TENTHS: [i64; 5] = [10, 20, 25, 50, 100];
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

    /// Writes its digits in plain decimal with `minus` for a minus: "12", "0.3", "-2500".
    fn write_digits(self, f: &mut impl fmt::Write, minus: char) -> fmt::Result {
        if self.mantissa < 0 {
            f.write_char(minus)?;
        }
        let mut m = self.mantissa.unsigned_abs();
        if m == 0 || self.exp10 >= 0 {
            write!(f, "{m}")?;
            if m != 0 {
                for _ in 0..self.exp10 {
                    f.write_char('0')?;
                }
            }
            return Ok(());
        }
        let mut frac = self.exp10.unsigned_abs();
        while frac > 0 && m.is_multiple_of(10) {
            m /= 10;
            frac -= 1;
        }
        let n = m.ilog10() + 1;
        if frac == 0 {
            write!(f, "{m}")
        } else if n <= frac {
            f.write_str("0.")?;
            for _ in n..frac {
                f.write_char('0')?;
            }
            write!(f, "{m}")
        } else {
            let p = 10u64.pow(frac);
            write!(f, "{}.{:0>w$}", m / p, m % p, w = frac as usize)
        }
    }

    /// As people read it, with a true minus sign: "12", "0.3", "−2500".
    pub fn text(self) -> String {
        self.shown().to_string()
    }

    /// [Self::text], written straight into a formatter.
    pub(crate) fn shown(self) -> impl fmt::Display {
        Shown(self)
    }

    /// The negation.
    pub fn negated(self) -> Self {
        Self { mantissa: -self.mantissa, exp10: self.exp10 }
    }
}

/// A round number as people read it ([Round::text]).
struct Shown(Round);

impl fmt::Display for Shown {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.write_digits(f, MINUS)
    }
}

/// The smallest round number at or above `x > 0`, within [ROUND_SLACK], from [ROUND_TENTHS]; None for a value that is not finite and
/// above zero.
pub fn round_up(x: f64) -> Option<Round> {
    round_up_of(x, &ROUND_TENTHS)
}

/// The smallest of `x > 0` rounded up to one of `tenths` times a power of ten, within [ROUND_SLACK].
fn round_up_of(x: f64, tenths: &[i64]) -> Option<Round> {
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

    /// The range in words with its unit: "±12 A", "0 to 5 V", "−3 to 9".
    pub fn text(&self, unit: &str) -> String {
        self.shown(unit).to_string()
    }

    /// [Self::text], written straight into a formatter.
    pub(crate) fn shown(self, unit: &str) -> impl fmt::Display + '_ {
        fmt::from_fn(move |f| {
            if self.symmetric() {
                write!(f, "\u{b1}{}", self.hi.shown())?;
            } else {
                write!(f, "{} to {}", self.lo.shown(), self.hi.shown())?;
            }
            write!(f, "{}", Unit(unit))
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
    /// The bounds: on a log axis each is zero or a signed power of ten.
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
    pub fn text(&self, unit: &str) -> String {
        self.shown(unit).to_string()
    }

    /// [Self::text], written straight into a formatter.
    pub(crate) fn shown(self, unit: &str) -> impl fmt::Display + '_ {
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

/// A round bound with its unit: a power of ten with a prefix ([decade_text]), any other as [Round::text].
fn round_shown(r: Round, unit: &str) -> impl fmt::Display + '_ {
    fmt::from_fn(move |f| match r.mantissa {
        0 => write!(f, "0{}", Unit(unit)),
        1 => write!(f, "{}", decade_shown(r.exp10, unit)),
        -1 => write!(f, "{MINUS}{}", decade_shown(r.exp10, unit)),
        _ => write!(f, "{}{}", r.shown(), Unit(unit)),
    })
}

/// SI prefixes from atto to exa, by thousands.
const PREFIXES: [&str; 13] = ["a", "f", "p", "n", "\u{b5}", "m", "", "k", "M", "G", "T", "P", "E"];
/// Where the empty prefix sits in [PREFIXES].
const PREFIX_ONE: i32 = 6;

/// Ten to `exp10` with `unit`, an SI prefix taking the thousands: "100 mA", "10 µA", "1 kV". Without a unit,
/// plain decimals from 0.001 to 1000, else "1e−6".
pub fn decade_text(exp10: i32, unit: &str) -> String {
    decade_shown(exp10, unit).to_string()
}

/// [decade_text], written straight into a formatter.
pub(crate) fn decade_shown(exp10: i32, unit: &str) -> impl fmt::Display + '_ {
    fmt::from_fn(move |f| {
        if unit.is_empty() {
            return if (-3..=3).contains(&exp10) {
                write!(f, "{}", Round { mantissa: 1, exp10 }.shown())
            } else {
                f.write_str("1e")?;
                write!(MinusSign::new(f), "{exp10}")
            };
        }
        let k = exp10.div_euclid(3).clamp(-PREFIX_ONE, PREFIX_ONE);
        let rest = exp10 - 3 * k;
        let prefix = usize::try_from(k + PREFIX_ONE).ok().and_then(|i| PREFIXES.get(i)).copied().unwrap_or("");
        write!(f, "{} {prefix}{unit}", Round { mantissa: 1, exp10: rest }.shown())
    })
}

/// What one stored number is worth, with `unit`: a power of ten with its prefix ([decade_text]), else exactly; without
/// a unit always in plain decimals.
pub fn worth_text(scale: Magnitude, unit: &str) -> String {
    worth_shown(scale, unit).to_string()
}

/// [worth_text], written straight into a formatter.
pub(crate) fn worth_shown(scale: Magnitude, unit: &str) -> impl fmt::Display + '_ {
    fmt::from_fn(move |f| {
        let one = super::cursor::value_shown(ww_tape::Element::I32, 1.0, scale, unit);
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
        let floor = near.min().unwrap_or(top - LOG_DECADES_MAX).clamp(top - LOG_DECADES_MAX, top - 1);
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
}
