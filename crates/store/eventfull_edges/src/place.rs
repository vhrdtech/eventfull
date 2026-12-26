//! Where on the clock a crossing lies: a whole tick and the part of a tick after it.

use exact_units::Ratio64;
use ww_tape::{ItemNum, SeriesTimeline};

use crate::Crossing;

/// An instant finer than a tick.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Place {
    pub tick: i64,
    /// From 0 to under 1.
    pub rest: f64,
}

/// Where input sample `sample` lies: a sample rate that is no whole number of ticks puts it between two.
fn of_sample(timeline: &SeriesTimeline, sample: u64) -> Option<Place> {
    let grid = timeline.grid_of(ItemNum::new(sample))?;
    let tick = grid.tick(timeline.period(), ItemNum::new(sample))?;
    Some(Place {
        tick,
        rest: rest_of(timeline.period(), sample.checked_sub(grid.grid_index)?),
    })
}

/// The part of a tick that `steps` samples of `period` ticks end past a whole one.
fn rest_of(period: Ratio64, steps: u64) -> f64 {
    let (num, den) = period.parts();
    let left = (u128::from(steps) * u128::from(num)) % u128::from(den);
    // both under 2^64: rounded to an f64
    left as f64 / den as f64
}

/// Where `crossing` lies on the clock of `timeline`; None past its ticks.
///
/// Whole ticks are kept apart from their rest, so the place is as fine late in a recording as at its start.
pub(crate) fn of(timeline: &SeriesTimeline, crossing: &Crossing) -> Option<Place> {
    let before = of_sample(timeline, crossing.sample)?;
    if crossing.part <= 0.0 {
        return Some(before);
    }
    let after = of_sample(timeline, crossing.sample.checked_add(1)?)?;
    // a sample period of ticks, far under 2^53
    let period = after.tick.checked_sub(before.tick)? as f64 + (after.rest - before.rest);
    let from = before.rest + crossing.part * period;
    let whole = from.floor();
    Some(Place { tick: before.tick.checked_add(whole as i64)?, rest: from - whole })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sample_between_two_ticks_keeps_its_rest_far_from_the_start() {
        // 48 kHz on a clock of nanoseconds: 62500 / 3 ticks a sample
        let period = Ratio64::new(62_500, 3).expect("a ratio");
        assert_eq!(rest_of(period, 0), 0.0);
        assert_eq!(rest_of(period, 1), 1.0 / 3.0);
        assert_eq!(rest_of(period, 3_000_000_000_001), 1.0 / 3.0, "exact after two years");
    }
}
