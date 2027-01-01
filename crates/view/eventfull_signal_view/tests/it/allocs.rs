//! What a warm frame allocates.

use eventfull_signal_view::{LogicLane, LogicScratch};
use eventfull_testalloc::count;

use crate::model::{axis, clock, row, signal, view};

#[test]
fn a_pan_within_what_is_kept_allocates_nothing() {
    let told: Vec<(i64, &str)> = (1..20_000).map(|i| (i * 97, ["10", "01", "0X"][i as usize % 3])).collect();
    let mut rows = [row(signal("00", &told, 2_000_000))];
    let (clock, mut lane, mut scratch) = (clock(), LogicLane::default(), LogicScratch::default());
    let axes: Vec<_> = (0..60).map(|i| axis(300_000 + i * 500, 1_000_000, 1_000.0)).collect();
    for axis in &axes {
        lane.lay_out(&view(axis, &clock), &mut rows, &mut scratch);
    }
    let before = count();
    for axis in &axes {
        lane.lay_out(&view(axis, &clock), &mut rows, &mut scratch);
    }
    assert_eq!(count() - before, 0, "allocations of 60 warm frames");
}
