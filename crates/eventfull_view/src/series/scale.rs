//! A series' value range: bounds on round numbers around its data, written exactly, and the map from a value to a
//! point across its lane.

use crate::axis::Orientation;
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
    /// Only on a broken invariant of this crate: the digits of a `Round` are a plain decimal.
    pub fn value(self) -> f64 {
        #[cfg(test)]
        tests::PARSES.with(|n| n.set(n.get() + 1));
        // the decimal text parses to the nearest f64, where a multiplication by a power of ten would round twice
        self.digits().parse().expect("plain decimal digits parse as f64")
    }

    /// Its digits in plain decimal, `-` for a minus: "12", "0.3", "-2500".
    fn digits(self) -> String {
        let neg = self.mantissa < 0;
        let mut d = self.mantissa.unsigned_abs().to_string();
        if self.mantissa == 0 {
            return d;
        }
        let e = self.exp10;
        if e >= 0 {
            d.extend(std::iter::repeat_n('0', e.unsigned_abs() as usize));
        } else {
            let frac = e.unsigned_abs() as usize;
            if d.len() <= frac {
                d = format!("{}{d}", "0".repeat(frac + 1 - d.len()));
            }
            d.insert(d.len() - frac, '.');
            while d.ends_with('0') {
                d.pop();
            }
            if d.ends_with('.') {
                d.pop();
            }
        }
        if neg { format!("-{d}") } else { d }
    }

    /// As people read it, with a true minus sign: "12", "0.3", "−2500".
    pub fn text(self) -> String {
        self.digits().replace('-', &MINUS.to_string())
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
        let t = if self.symmetric() {
            format!("\u{b1}{}", self.hi.text())
        } else {
            format!("{} to {}", self.lo.text(), self.hi.text())
        };
        with_unit(t, unit)
    }
}

/// `t` and its unit, a space between; `t` alone without a unit.
pub(super) fn with_unit(t: String, unit: &str) -> String {
    if unit.is_empty() { t } else { format!("{t} {unit}") }
}

/// Where values fall across a lane: the range between two points across.
///
/// The range's bounds are parsed to `f64` once, when the map is made: [Self::across] runs per column and sample.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ValueMap {
    range: ValueRange,
    /// The range's bounds as `f64`.
    lo: f64,
    hi: f64,
    across_lo: f64,
    across_hi: f64,
}

impl ValueMap {
    /// The map of `range` over a lane from `across0` to `across1`, `pad` points clear of each edge: higher values
    /// up a horizontal row, to the right in a vertical one.
    pub fn new(range: ValueRange, (across0, across1): (f64, f64), pad: f64, o: Orientation) -> Self {
        let (a, b) = (across0 + pad, (across1 - pad).max(across0 + pad));
        let (across_lo, across_hi) = match o {
            Orientation::Horizontal => (b, a),
            Orientation::Vertical => (a, b),
        };
        Self {
            range,
            lo: range.lo.value(),
            hi: range.hi.value(),
            across_lo,
            across_hi,
        }
    }

    /// The range drawn.
    pub fn range(&self) -> ValueRange {
        self.range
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
        self.across_lo + (v - self.lo) / (self.hi - self.lo) * (self.across_hi - self.across_lo)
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
        let map = ValueMap::new(range, (0.0, 72.0), 2.0, Orientation::Horizontal);
        let before = PARSES.with(Cell::get);
        let sum: f64 = (0..1000).map(|k| map.across(f64::from(k) / 100.0)).sum();
        assert!(sum.is_finite(), "points across are finite: {sum}");
        assert_eq!(PARSES.with(Cell::get), before, "across parsed a bound");
    }
}
