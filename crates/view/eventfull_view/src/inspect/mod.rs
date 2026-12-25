//! What the inspector of a track shows (TL-328), as data: no egui, no drawing.

pub mod contents;
pub mod made_from;
pub mod overview;
pub mod section;
pub mod storage;
pub mod time;
pub mod type_tree;
pub mod words;

use eventfull_core::TrackKindOwned;
use eventfull_time::Tick;
use exact_units::Ratio64;

/// The ticks a sample or a time step stands for, a part of one counted whole.
fn ticks_of(period: Ratio64) -> i64 {
    let (ticks, parts) = period.parts();
    i64::try_from(ticks.div_ceil(parts.max(1))).unwrap_or(i64::MAX)
}

/// Where a track of `kind` ends whose last item, sample or time step starts at `last`: a sample lasts one period.
fn end_after(kind: &TrackKindOwned, last: Tick) -> Tick {
    match kind {
        TrackKindOwned::Series(s) => Tick(last.0.saturating_add(ticks_of(s.period))),
        _ => last,
    }
}
