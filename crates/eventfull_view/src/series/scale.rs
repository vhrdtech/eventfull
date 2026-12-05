//! A series' value axis: linear or logarithmic, bounds on round numbers around its data, written exactly, and the map
//! from a value to a point across its lane.
//!
//! A log axis is symmetric: values within its floor of zero, either side, are spaced linearly, and each decade past it
//! takes the same room. Zero, negative values and a meter's quiet stretch near zero all stay on the axis, on the side
//! of their sign; nothing is dropped or clamped. The floor is the decade under the smallest magnitude the data holds
//! away from zero (from each scale's own extent), and lies 1 to [LOG_DECADES_MAX] decades under the top.

use std::fmt::{self, Write as _};

use exact_units::format::{Digits as Places, Format, Minus, Pad};
use exact_units::{Fraction, Magnitude, Prefix};
use shrink_wrap::prelude::*;

use crate::axis::Orientation;
use crate::digits::{MinusSign, StackText};
use crate::ruler::MINUS;

use super::units::DisplayUnit;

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
                write!(f, "\u{b1}{}", d.round_shown(self.hi))?;
            } else {
                write!(f, "{} to {}", d.round_shown(self.lo), d.round_shown(self.hi))?;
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

/// A round bound with its unit: a power of ten with a prefix ([decade_text]), any other as [Round::text].
fn round_shown(r: Round, unit: DisplayUnit<'_>) -> impl fmt::Display + '_ {
    fmt::from_fn(move |f| match r.mantissa {
        0 => write!(f, "0{}", unit_after(unit, Prefix::Unit)),
        1 => write!(f, "{}", decade_shown(r.exp10, unit)),
        -1 => write!(f, "{MINUS}{}", decade_shown(r.exp10, unit)),
        _ => write!(f, "{}{}", r.shown(), unit_after(unit, Prefix::Unit)),
    })
}

/// `unit` after a number in `prefix`, with the space before it, as exact_units writes it: " mm/s"; nothing without a
/// unit.
pub(crate) fn unit_after(unit: DisplayUnit<'_>, prefix: Prefix) -> impl fmt::Display + '_ {
    fmt::from_fn(move |f| match unit.tree() {
        Some(t) => write!(f, " {}", Format::new().prefix(prefix).unit(&t)),
        None => Ok(()),
    })
}

/// The power of ten by thousands a lane without a unit writes after its digits goes from 10^−18 to 10^18: this many
/// thousands either side.
const PREFIX_ONE: i32 = 6;

/// Ten to `exp10` with `unit`, in the SI prefix exact_units chooses: "100 mA", "10 µA", "1 kV", "100 mm²".
///
/// Without a unit, or with one that takes no prefix ([super::takes_prefix], [DisplayUnit]), plain decimals from 0.001 to 1000, else
/// "1e−6": "0.01 °", "1e−6 °".
pub fn decade_text<'u>(exp10: i32, unit: impl Into<DisplayUnit<'u>>) -> String {
    decade_shown(exp10, unit).to_string()
}

/// [decade_text], written straight into a formatter.
pub(crate) fn decade_shown<'u>(exp10: i32, unit: impl Into<DisplayUnit<'u>>) -> impl fmt::Display + 'u {
    let unit = unit.into();
    fmt::from_fn(move |f| match unit.tree() {
        Some(t) if unit.takes_prefix() || (unit.read().is_some() && (-3..=3).contains(&exp10)) => {
            write!(f, "{}", Format::new().minus(Minus::Sign).value(Fraction::pow10(exp10), &t))
        }
        _ => {
            if (-3..=3).contains(&exp10) {
                write!(f, "{}", Round { mantissa: 1, exp10 }.shown())?;
            } else {
                f.write_str("1e")?;
                write!(MinusSign::new(f), "{exp10}")?;
            }
            write!(f, "{}", unit_after(unit, Prefix::Unit))
        }
    })
}

/// What one stored number is worth, with `unit`: a power of ten with its prefix ([decade_text]), else exactly; without
/// a unit always in plain decimals.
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

/// Where a lane's fixed-width numbers put their digits (TL-157).
///
/// They take the integer digits of the range's bound of the larger magnitude in the lane's prefix, with a sign slot
/// before them; the padding fills the digits a value does not use.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FixedWidth {
    /// Integer digits, 1 at the least.
    pub ints: usize,
    /// What fills those a value does not use.
    pub padding: Padding,
}

impl FixedWidth {
    /// The width of numbers `digits` writes over `range`, as `width` says; None for [NumberWidth::Natural].
    pub fn of_lane(range: ValueRange, digits: LaneDigits, width: NumberWidth) -> Option<Self> {
        let NumberWidth::Fixed { padding } = width else { return None };
        let top = range.lo.decade().max(range.hi.decade());
        let ints = top.and_then(|e| usize::try_from(e - digits.exp10 + 1).ok()).unwrap_or(1).max(1);
        Some(Self { ints, padding })
    }

    /// Writes `number`, a number as written at its natural width, with or without a leading minus, at this width.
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

/// The most decimals a lane writes, where the prefixes run out under a tiny range.
const LANE_DECIMALS_MAX: usize = 20;
/// Decades a lane without a unit writes in plain decimals, from 0.001 to under a million; past them it writes a
/// power of ten by thousands after the digits: "561e−9".
const PLAIN_DECADES: std::ops::RangeInclusive<i32> = -3..=5;
/// The lowest decade a lane in a unit without prefixes ([super::takes_prefix], [DisplayUnit]) counts its digits from: under a range
/// this small it writes the decimals of 0.001, and values below them read as 0 ("0.00000 °"), never as noise.
const UNPREFIXED_DECADE_MIN: i32 = -3;

/// How a lane writes its values: one SI prefix for the whole lane and a fixed count of decimals (TL-45).
///
/// The prefix and the decimals come from the larger magnitude of the range's bounds, the way [decade_text] picks a
/// prefix, with the significant digits asked for there ([Digits]). A value read at the cursor then keeps its width as
/// it changes: with 3 digits, on a range of ±1 m/s, "0.70 m/s" and "0.71 m/s"; on ±800 mm/s, "700 mm/s"; on 0 to
/// 1 mm, "0.12 mm". Without a unit there is no prefix: values from 0.001 to under a million are plain decimals,
/// others carry a power of ten by thousands: "0.561", "561e−9".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LaneDigits {
    /// What a 1 written in the prefixed unit is worth in the unit, as a power of ten: the power of the prefix
    /// exact_units chooses, on the whole unit ([Self::prefix]), −3 for "mm", −6 for "mm²"; without a unit the power
    /// of ten after the digits.
    pub exp10: i32,
    /// Decimals after the point, in the prefixed unit.
    pub decimals: usize,
}

impl LaneDigits {
    /// The digits of a lane over `range` writing `digits` significant digits, with `unit` or none: from its bound of
    /// the larger magnitude; a range of zeros as values near 1.
    pub fn of_range<'u>(range: ValueRange, digits: u8, unit: impl Into<DisplayUnit<'u>>) -> Self {
        Self::of_decade(range.lo.decade().max(range.hi.decade()), digits, unit.into())
    }

    /// The digits of a lane over `range` writing `digits` significant digits, with `unit` or none, counted as `from`
    /// says: the prefix of [Self::of_range]; its decimals, or those of `digits` over the range's span where they are
    /// more ([DigitsFrom::Span]).
    pub fn of_lane<'u>(range: ValueRange, (digits, from): (u8, DigitsFrom), unit: impl Into<DisplayUnit<'u>>) -> Self {
        let unit = unit.into();
        let bound = Self::of_range(range, digits, unit);
        if matches!(from, DigitsFrom::Bound) {
            return bound;
        }
        let Some(e) = range.hi.decade_below(range.lo) else { return bound };
        let e = if unit.is_empty() || unit.takes_prefix() {
            e
        } else {
            e.max(UNPREFIXED_DECADE_MIN)
        };
        let span = usize::try_from(i32::from(digits) - 1 - (e - bound.exp10)).unwrap_or(0).min(LANE_DECIMALS_MAX);
        Self { decimals: bound.decimals.max(span), ..bound }
    }

    /// The digits of values near `v` writing `digits` significant digits, with `unit` or none: for a log axis or a
    /// decoded field, whose values span decades; zero and a value that is not finite as values near 1.
    pub fn of_value<'u>(v: f64, digits: u8, unit: impl Into<DisplayUnit<'u>>) -> Self {
        Self::of_decade(if v.is_finite() && v != 0.0 { decade_down(v.abs()) } else { None }, digits, unit.into())
    }

    /// The digits of values whose leading digit is at ten to `decade`; None as values near 1. A unit without prefixes
    /// ([super::takes_prefix], [DisplayUnit]) writes plain decimals, counted from [UNPREFIXED_DECADE_MIN] at the least.
    fn of_decade(decade: Option<i32>, digits: u8, unit: DisplayUnit<'_>) -> Self {
        let e = decade.unwrap_or(0);
        let exp10 = match unit.tree() {
            None if PLAIN_DECADES.contains(&e) => 0,
            None => 3 * e.div_euclid(3).clamp(-PREFIX_ONE, PREFIX_ONE),
            Some(_) => match unit.read() {
                // every prefix exact_units chooses is a power of ten
                Some(t) => Format::new().prefix_for(Fraction::pow10(e), &t).pow10().map_or(0, i32::from),
                None => 0,
            },
        };
        let e = if unit.is_empty() || unit.takes_prefix() {
            e
        } else {
            e.max(UNPREFIXED_DECADE_MIN)
        };
        let decimals = usize::try_from(i32::from(digits) - 1 - (e - exp10)).unwrap_or(0).min(LANE_DECIMALS_MAX);
        Self { exp10, decimals }
    }

    /// Without a prefix, with `decimals` after the point.
    pub const fn plain(decimals: usize) -> Self {
        Self { exp10: 0, decimals }
    }

    /// The SI prefix of [Self::exp10], on the whole unit as exact_units writes it: `Micro` on m² is "mm²". A power of
    /// ten no prefix names gives none: the value is then written in the unit itself.
    pub fn prefix(self) -> Prefix {
        i8::try_from(self.exp10).ok().and_then(Prefix::from_pow10).unwrap_or(Prefix::Unit)
    }

    /// `v`, in the unit, with the prefix, the decimals and `unit`: "700 mm/s", "−0.12 mm"; without a unit "0.561",
    /// "561e−9"; NaN and infinities by name.
    pub fn value_text<'u>(self, v: f64, unit: impl Into<DisplayUnit<'u>>) -> String {
        self.value_shown(v, unit).to_string()
    }

    /// [Self::value_text], written straight into a formatter.
    pub(crate) fn value_shown<'u>(self, v: f64, unit: impl Into<DisplayUnit<'u>>) -> impl fmt::Display + 'u {
        self.fixed_shown(v, unit, None)
    }

    /// [Self::value_text] at the fixed width `w` (TL-157): with figure spaces on ±50 V, "\u{2007}\u{2007}5.00 V" and
    /// "−12.30 V"; NaN and infinities at their natural width.
    pub fn fixed_text<'u>(self, v: f64, unit: impl Into<DisplayUnit<'u>>, w: FixedWidth) -> String {
        self.fixed_shown(v, unit, Some(w)).to_string()
    }

    /// [Self::value_text], at the fixed width `w` where there is one, written straight into a formatter: with a unit by
    /// exact_units' formatter, in this prefix and these decimals, with a true minus sign; without one the digits and a
    /// power of ten after them.
    pub(crate) fn fixed_shown<'u>(self, v: f64, unit: impl Into<DisplayUnit<'u>>, w: Option<FixedWidth>) -> impl fmt::Display + 'u {
        let unit = unit.into();
        fmt::from_fn(move |f| {
            let w = w.filter(|_| v.is_finite());
            if let Some(t) = unit.tree() {
                let places = Places::Decimals(u8::try_from(self.decimals).unwrap_or(u8::MAX));
                let mut format = Format::new().minus(Minus::Sign).digits(places).prefix(self.prefix());
                if let Some(w) = w {
                    format = format.width(u8::try_from(w.ints).unwrap_or(u8::MAX), w.padding.pad());
                }
                return write!(f, "{}", format.value(v, &t));
            }
            write!(f, "{}", FixedWidth::shown(w, self.number_shown(v)))?;
            // no power of ten after a name or a zero
            if v.is_finite() && !self.rounds_to_zero(v) {
                write!(f, "{}", self.unit_shown(unit))?;
            }
            Ok(())
        })
    }

    /// `v` in the prefixed unit, as a plain decimal: a value that rounds to zero without a sign, NaN and infinities by
    /// name.
    pub(crate) fn number_shown(self, v: f64) -> impl fmt::Display {
        fmt::from_fn(move |f| {
            if v.is_nan() {
                return f.write_str("NaN");
            }
            if v.is_infinite() {
                return f.write_str(if v > 0.0 { "+inf" } else { "\u{2212}inf" });
            }
            let d = self.decimals;
            if self.rounds_to_zero(v) {
                return write!(f, "{:.d$}", 0.0);
            }
            write!(MinusSign::new(f), "{:.d$}", self.in_prefix(v))
        })
    }

    /// `v` in the prefixed unit: a power of ten up to 10^22 is exact in f64, one rounding in the multiplication or the
    /// division.
    fn in_prefix(self, v: f64) -> f64 {
        if self.exp10 <= 0 {
            v * 10f64.powi(-self.exp10)
        } else {
            v / 10f64.powi(self.exp10)
        }
    }

    /// Whether `v` rounds to zero at these decimals.
    fn rounds_to_zero(self, v: f64) -> bool {
        (self.in_prefix(v) * 10f64.powi(i32::try_from(self.decimals).unwrap_or(0))).round() == 0.0
    }

    /// The round number `r` in the prefixed unit, exactly, without a unit: on a lane in mm, 0.25 m is "250".
    pub(crate) fn round_shown(self, r: Round) -> impl fmt::Display {
        Round { mantissa: r.mantissa, exp10: r.exp10 - self.exp10 }.shown()
    }

    /// [Self::round_shown] at the fixed width `w` where there is one (TL-157).
    pub(crate) fn round_fixed_shown(self, r: Round, w: Option<FixedWidth>) -> impl fmt::Display {
        FixedWidth::shown(w, self.round_shown(r))
    }

    /// `unit` with the prefix after a space, as exact_units writes it: " mm/s"; without a unit the power of ten,
    /// "e−9", or nothing.
    pub(crate) fn unit_shown(self, unit: DisplayUnit<'_>) -> impl fmt::Display + '_ {
        fmt::from_fn(move |f| match (unit.tree(), self.exp10) {
            (Some(_), _) => write!(f, "{}", unit_after(unit, self.prefix())),
            (None, 0) => Ok(()),
            (None, e) => write!(MinusSign::new(f), "e{e}"),
        })
    }

    /// `unit` with the prefix, without a space before it, as exact_units writes it: "mm²", for a column of numbers.
    pub(crate) fn unit_alone(self, unit: DisplayUnit<'_>) -> impl fmt::Display + '_ {
        fmt::from_fn(move |f| match unit.tree() {
            Some(t) => write!(f, "{}", Format::new().prefix(self.prefix()).unit(&t)),
            None => Ok(()),
        })
    }
}

impl Round {
    /// The power of ten of its leading digit: 2 for 250, −1 for 0.12; None for zero.
    fn decade(self) -> Option<i32> {
        let m = self.mantissa.unsigned_abs();
        (m != 0).then(|| self.exp10.saturating_add_unsigned(m.ilog10()))
    }

    /// The power of ten of the leading digit of its distance above `lo`, exactly: −1 from 1000.1 to 1000.3; None when
    /// it is not above `lo`, or past what an `i128` holds.
    fn decade_below(self, lo: Self) -> Option<i32> {
        let e = self.exp10.min(lo.exp10);
        let at = |r: Self| i128::from(r.mantissa).checked_mul(10i128.checked_pow((r.exp10 - e).try_into().ok()?)?);
        let d = at(self)?.checked_sub(at(lo)?)?;
        (d > 0).then(|| e.saturating_add_unsigned(d.unsigned_abs().ilog10()))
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
        assert_eq!(mm, LaneDigits { exp10: -3, decimals: 0 });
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
        assert_eq!(unit.value_text(f64::INFINITY, ""), "+inf");
        let tiny = LaneDigits::of_range(range((-5, -7), (5, -7)), 4, "");
        assert_eq!(tiny, LaneDigits { exp10: -9, decimals: 1 });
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
        assert_eq!(range((10_001, -1), (10_003, -1)).hi.decade_below(range((10_001, -1), (10_003, -1)).lo), Some(-1));
        assert_eq!(Round { mantissa: 5, exp10: 0 }.decade_below(Round { mantissa: 5, exp10: 0 }), None, "no span");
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

    /// TL-45: degrees, standard gravity and percent take no prefix: a lane writes plain decimals, and a value under
    /// the lane's resolution reads as 0, never "−23.9 n°" or "242 mg".
    #[test]
    fn a_unit_without_prefixes_writes_plain_decimals() {
        let of = |lo, hi, digits, unit| LaneDigits::of_range(range(lo, hi), digits, unit);
        // a slip angle of noise: ±100 n° writes the decimals of 0.001 ° at the most
        let noise = of((-1, -7), (1, -7), 4, "\u{b0}");
        assert_eq!(noise, LaneDigits::plain(6));
        assert_eq!(noise.value_text(-23.9e-9, "\u{b0}"), "0.000000 \u{b0}");
        assert_eq!(noise.value_text(-0.000_012_34, "\u{b0}"), "\u{2212}0.000012 \u{b0}");
        assert_eq!(of((-25, 0), (25, 0), 4, "\u{b0}").value_text(-23.94, "\u{b0}"), "\u{2212}23.94 \u{b0}");
        assert_eq!(of((-5, -1), (5, -1), 3, "g").value_text(0.2424, "g"), "0.242 g");
        assert_eq!(of((0, 0), (15, 2), 3, "%").value_text(1234.0, "%"), "1234 %");
        assert_eq!(of((0, 0), (1, 0), 3, "\u{b0}/s").value_text(0.5, "\u{b0}/s"), "0.50 \u{b0}/s");
        // over a narrow span too
        let span = LaneDigits::of_lane(range((10_000_001, -7), (10_000_002, -7)), (3, DigitsFrom::Span), "\u{b0}");
        assert_eq!(span.value_text(1.000_000_15, "\u{b0}"), "1.00000 \u{b0}");
        assert_eq!(LaneDigits::of_value(4.56e-8, 3, "\u{b0}").value_text(4.56e-8, "\u{b0}"), "0.00000 \u{b0}");
        // ticks and ranges: exact, without a prefix
        assert_eq!(decade_text(-9, "\u{b0}"), "1e\u{2212}9 \u{b0}");
        assert_eq!(decade_text(-2, "g"), "0.01 g");
        assert_eq!(range((-1, -7), (1, -7)).text("\u{b0}"), "\u{b1}0.0000001 \u{b0}");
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
        let d = LaneDigits::of_range(r, 4, "V");
        let spaces = FixedWidth::of_lane(r, d, NumberWidth::Fixed { padding: Padding::FigureSpace }).expect("fixed");
        let zeros = FixedWidth::of_lane(r, d, NumberWidth::Fixed { padding: Padding::Zeros }).expect("fixed");
        assert_eq!(spaces, FixedWidth { ints: 2, padding: Padding::FigureSpace });
        assert_eq!(FixedWidth::of_lane(r, d, NumberWidth::Natural), None, "natural: no width");
        let t = |v, w| d.fixed_text(v, "V", w);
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
        let d = LaneDigits::of_range(r, 4, "V");
        let spaces = FixedWidth::of_lane(r, d, NumberWidth::Fixed { padding: Padding::FigureSpace }).expect("fixed");
        let zeros = FixedWidth::of_lane(r, d, NumberWidth::Fixed { padding: Padding::Zeros }).expect("fixed");
        let t = |v, w| d.fixed_text(v, "V", w);
        assert_eq!(t(123.4, spaces), format!("{F}123.40 V"));
        assert_eq!(t(-123.4, zeros), "\u{2212}123.40 V");
        assert_eq!(d.fixed_text(f64::NAN, "V", spaces), "NaN V", "a name at its natural width");
        // one prefix from the bound: ±800 mm/s keeps millimetres for a small value
        let mm_range = range((-8, -1), (8, -1));
        let mm = LaneDigits::of_range(mm_range, 3, "m/s");
        let w = FixedWidth::of_lane(mm_range, mm, NumberWidth::Fixed { padding: Padding::FigureSpace }).expect("fixed");
        assert_eq!(mm.fixed_text(0.007, "m/s", w), format!("{F}{F}{F}7 mm/s"));
        // the round bounds of the value ticks
        assert_eq!(d.round_fixed_shown(r.lo, Some(spaces)).to_string(), "\u{2212}50");
        assert_eq!(d.round_fixed_shown(Round { mantissa: 5, exp10: 0 }, Some(zeros)).to_string(), format!("{F}05"));
        assert_eq!(d.round_fixed_shown(Round { mantissa: 5, exp10: 0 }, None).to_string(), "5");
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
        assert_eq!(d, LaneDigits { exp10: -6, decimals: 0 });
        let w = FixedWidth::of_lane(r, d, NumberWidth::Fixed { padding: Padding::FigureSpace }).expect("fixed");
        assert_eq!(w.ints, 3);
        assert_eq!(d.fixed_text(-7.4e-5, "m\u{b2}", w), format!("{F}\u{2212}74 mm\u{b2}"));
        assert_eq!(d.fixed_text(4.0e-4, "m\u{b2}", w), format!("{F}400 mm\u{b2}"));
        assert_eq!(d.round_fixed_shown(r.hi, Some(w)).to_string(), format!("{F}500"));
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
