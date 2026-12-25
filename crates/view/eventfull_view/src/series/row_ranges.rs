//! The value ranges of a lane's rows, a channel in each, where the lane's range follows the window (TL-308): each row's
//! is centred on what its own channel shows, and all have the span of the channel that swings most. Channels at
//! different levels fill their rows, and their amplitudes still compare.

use super::range::AutoRange;
use super::scale::{ROUND_SLACK, Round, STEP_TENTHS, STEPS_MAX, ValueRange, round_up_of};

/// Rows take ranges of their own where the range over all of them is this many times one row's; else they share it:
/// channels at one level keep one scale, zero at the same place in each row.
const SHARED_SPANS_MAX: f64 = 1.1;
/// Steps of round bounds in the widest channel's span, at most: the rounding takes a tenth to a fifth of it a side.
const ROUND_STEPS: f64 = 10.0;

/// Ranges of one span, their bounds on multiples of one step.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct RowRanges {
    /// The step, a round number.
    step: Round,
    /// The step's value.
    size: f64,
    /// Steps in each range.
    steps: i64,
    /// The middle of the range over every row: where a row that shows no value is centred.
    middle: f64,
}

impl RowRanges {
    /// The ranges of rows that show `rows`, lowest and highest value each, None for one that shows none, their bounds
    /// as `auto` says. None where the rows share `shared`, the range over all of them: it is hardly wider than one
    /// row's own, or no row's values have a span.
    pub(super) fn of(rows: &[Option<(f64, f64)>], auto: AutoRange, shared: ValueRange) -> Option<Self> {
        let span = rows.iter().flatten().map(|(lo, hi)| hi - lo).fold(0.0, f64::max);
        if !(span.is_finite() && span > 0.0) {
            return None;
        }
        let step = match auto {
            AutoRange::MinMax => Round::tight_step(span),
            _ => round_up_of(span / ROUND_STEPS, &STEP_TENTHS)?,
        };
        let (lo, hi) = (shared.lo.value(), shared.hi.value());
        let mut ranges = Self {
            step,
            size: step.value(),
            steps: 1,
            middle: f64::midpoint(lo, hi),
        };
        // past what an f64 counts one by one no step tells two bounds apart
        if lo.abs().max(hi.abs()) / ranges.size >= STEPS_MAX {
            return None;
        }
        for &row in rows.iter().flatten() {
            let (from, to) = ranges.around(row);
            ranges.steps = ranges.steps.max(to - from);
        }
        #[expect(clippy::cast_precision_loss, reason = "a few hundred steps")]
        let one = ranges.steps as f64 * ranges.size;
        (hi - lo > one * SHARED_SPANS_MAX).then_some(ranges)
    }

    /// The range of a row that shows `row`, lowest and highest value: around its middle as near as the steps allow.
    pub(super) fn range(&self, row: Option<(f64, f64)>) -> ValueRange {
        let (lo, hi) = row.unwrap_or((self.middle, self.middle));
        let (from, to) = self.around((lo, hi));
        #[expect(clippy::cast_precision_loss, reason = "a few hundred steps")]
        let half = self.steps as f64 / 2.0;
        #[expect(clippy::cast_possible_truncation, reason = "whole steps under 2^53")]
        let centred = (f64::midpoint(lo, hi) / self.size - half).round() as i64;
        // never past the row's own values, whatever the rounding
        let first = centred.max(to - self.steps).min(from);
        let bound = |n: i64| match n * self.step.mantissa {
            0 => Round::ZERO,
            mantissa => Round { mantissa, ..self.step },
        };
        ValueRange { lo: bound(first), hi: bound(first + self.steps) }
    }

    /// The whole steps from at or under `lo` to at or above `hi`; a value within [ROUND_SLACK] of a step is on it.
    fn around(&self, (lo, hi): (f64, f64)) -> (i64, i64) {
        let whole = |v: f64, to: fn(f64) -> f64| {
            let (n, near) = (v / self.size, (v / self.size).round());
            let on = (n - near).abs() <= ROUND_SLACK * near.abs().max(1.0);
            #[expect(clippy::cast_possible_truncation, reason = "whole steps under 2^53")]
            let n = if on { near } else { to(n) } as i64;
            n
        };
        (whole(lo, f64::floor), whole(hi, f64::ceil))
    }
}
