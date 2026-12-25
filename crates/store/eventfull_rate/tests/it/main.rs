//! The rate producer: the counter against a naive count, the settings' refusals, then the producer over a store on a
//! synthetic events track, whole, filtered, live and rerun.

#![expect(clippy::indexing_slicing, reason = "tests index what they built; a wrong index is a failed test")]

mod counter;
mod producer;
mod settings;

use eventfull_rate::{Counts, Windows};
use exact_units::{Nanos, Ratio64};

/// `window` and `step` on a clock of a tick a nanosecond: as many ticks.
fn windows(window: u64, step: u64) -> Windows {
    Windows::new(Nanos::new(window), Nanos::new(step), Ratio64::int(1_000_000_000).expect("positive")).expect("windows")
}

/// The count of each window in order, from runs of the same count.
fn expand(counts: &[Counts]) -> Vec<u32> {
    counts
        .iter()
        .flat_map(|c| std::iter::repeat_n(c.count, usize::try_from(c.windows).expect("few windows")))
        .collect()
}

/// The first window's start and each window's count, counted item by item over every window.
pub(crate) fn naive(window: i64, step: i64, starts: &[i64], span: Option<(i64, i64)>) -> (i64, Vec<u32>) {
    let (first, last) = match span {
        Some((a, b)) => ((a - window).div_euclid(step) + 1, (b - 1).div_euclid(step)),
        None => ((starts[0] - window).div_euclid(step) + 1, starts[starts.len() - 1].div_euclid(step)),
    };
    let inside = |t: i64| span.is_none_or(|(a, b)| a <= t && t < b);
    let counts = (first..=last)
        .map(|k| starts.iter().filter(|&&t| k * step <= t && t < k * step + window && inside(t)).count() as u32)
        .collect();
    (first * step, counts)
}
