//! A power law fitted by maximum likelihood over a range of values (AX-2).
//!
//! Over `lo..=hi` the density is `x^-alpha` truncated to the range. In `u = ln(x / lo)`, `0..=ln(hi / lo)`, that is an
//! exponential density in `s = 1 - alpha`, and the likelihood is greatest where the model's mean of `u` is the values'
//! mean of `u`: one monotone equation, solved by bisection. Its standard error is the Fisher information's: one over
//! the square root of `n` times the variance of `u` at the fitted exponent.

use super::Range;

/// Bisection steps; each halves the bracket of `s`.
const STEPS_MAX: u32 = 200;
/// Below this `|s * U|` the mean and the law's distribution use their series in `s`, where the closed forms cancel.
const SERIES_BELOW: f64 = 1e-6;
/// Below this `|s * U|` the variance uses its series: its closed form cancels two terms of `1 / s^2`.
const VARIANCE_SERIES_BELOW: f64 = 1e-2;
/// The largest `|s * U|` tried: `exp` of it stays finite.
const EXPONENT_MAX: f64 = 600.0;

/// A power law fitted to the values in a range: `p(x)` proportional to `x^-alpha` over `range`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PowerLaw {
    /// The exponent of the density, positive for a falling one: sizes of crackling noise give about 1.3 to 2.
    pub alpha: f64,
    /// The standard error of `alpha`.
    pub sigma: f64,
    /// The range fitted over, positive.
    pub range: Range,
    /// The values in the range.
    pub n: u64,
}

impl PowerLaw {
    /// Fits a power law to `values` (ascending, finite) that lie in `range`. None when the range does not lie above 0
    /// or is a point, or holds fewer than 2 distinct values.
    pub(super) fn fit(sorted: &[f64], range: Range) -> Option<Self> {
        if !(range.lo > 0.0 && range.hi > range.lo) {
            return None;
        }
        let from = sorted.partition_point(|&v| v < range.lo);
        let to = sorted.partition_point(|&v| v <= range.hi);
        let inside = sorted.get(from..to)?;
        let (first, last) = (inside.first()?, inside.last()?);
        if first == last {
            return None;
        }
        let width = (range.hi / range.lo).ln();
        let n = inside.len() as f64;
        let mean = inside.iter().map(|&v| (v / range.lo).ln()).sum::<f64>() / n;
        let s = solve(mean, width);
        let variance = variance_u(s, width);
        Some(Self {
            alpha: 1.0 - s,
            sigma: 1.0 / (n * variance).sqrt(),
            range,
            n: inside.len() as u64,
        })
    }

    /// The fraction of the fitted law's values at or below `x`, 0 below its range, 1 above it.
    pub fn cdf(&self, x: f64) -> f64 {
        if x <= self.range.lo {
            return 0.0;
        }
        if x >= self.range.hi {
            return 1.0;
        }
        let width = (self.range.hi / self.range.lo).ln();
        let u = (x / self.range.lo).ln();
        let s = 1.0 - self.alpha;
        if (s * width).abs() < SERIES_BELOW {
            return u / width;
        }
        (s * u).exp_m1() / (s * width).exp_m1()
    }

    /// How many of its `n` values the fitted law expects in `a..b`.
    pub fn expected(&self, a: f64, b: f64) -> f64 {
        self.n as f64 * (self.cdf(b) - self.cdf(a)).max(0.0)
    }
}

/// The model's mean of `u` over `0..=width` at exponent `s`.
fn mean_u(s: f64, width: f64) -> f64 {
    let x = s * width;
    if x.abs() < SERIES_BELOW {
        return width / 2.0 + s * width * width / 12.0;
    }
    // width / (1 - e^-x) - 1 / s, with 1 - e^-x as -expm1(-x).
    width / -(-x).exp_m1() - 1.0 / s
}

/// The model's variance of `u` over `0..=width` at exponent `s`: the derivative of its mean.
fn variance_u(s: f64, width: f64) -> f64 {
    let x = s * width;
    if x.abs() < VARIANCE_SERIES_BELOW {
        return width * width * (1.0 / 12.0 - x * x / 720.0);
    }
    let half = (x / 2.0).sinh();
    1.0 / (s * s) - width * width / (4.0 * half * half)
}

/// The exponent `s` whose mean of `u` is `mean`, `0 < mean < width`: the model's mean rises with `s`.
fn solve(mean: f64, width: f64) -> f64 {
    let limit = EXPONENT_MAX / width;
    let (mut lo, mut hi) = (-limit, limit);
    for _ in 0..STEPS_MAX {
        let mid = lo + (hi - lo) / 2.0;
        if mid <= lo || mid >= hi {
            break;
        }
        if mean_u(mid, width) < mean {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    lo + (hi - lo) / 2.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mean_is_continuous_at_zero() {
        let w = 5.0;
        let near = mean_u(2e-7, w);
        let series = mean_u(0.0, w);
        assert!((near - series).abs() < 1e-6, "{near} vs {series}");
        assert!((variance_u(2e-7, w) - variance_u(0.0, w)).abs() < 1e-5);
    }

    #[test]
    fn mean_rises_with_s() {
        let w = 3.0;
        let mut last = 0.0;
        for i in -100..=100 {
            let m = mean_u(f64::from(i) / 10.0, w);
            assert!(m > last, "{m} after {last}");
            assert!(m > 0.0 && m < w, "{m} out of 0..{w}");
            last = m;
        }
    }
}
