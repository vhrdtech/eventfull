//! The level of IQ.

use eventfull_example_pipeline::{Above, LevelSettings, module};
use eventfull_pipeline_testkit::{Tape, check_pipeline};
use eventfull_time::Tick;
use ww_tape::Ratio64;

use crate::PROGRAM;

/// `count` samples of IQ whose I is `height` in the middle third, and 0 elsewhere.
fn iq(count: usize, height: i16) -> Vec<i16> {
    let middle = count / 3..count - count / 3;
    (0..count).flat_map(|n| [if middle.contains(&n) { height } else { 0 }, 0]).collect()
}

#[test]
fn a_burst_of_power_is_one_item_and_the_level_is_exact_in_time() {
    // 30 samples in 8 ticks: the period is no whole number of ticks
    let period = Ratio64::new(8, 30).expect("a period");
    let stretches = [(Tick(1000), iq(64 * 300 + 13, 24_576)), (Tick(1_000_000), iq(64 * 30, 32_767))];
    let tape = Tape::new().samples("iq", 2, period, &stretches).closed();
    let given = check_pipeline(&module(), "level", &LevelSettings::default(), (&tape, &[1]), &[true, true], Some(PROGRAM));

    let level = given.track("Level").floats();
    assert_eq!(level.len(), 330, "the 13 samples before the break fill no window");
    assert_eq!(level.first(), Some(&(1000, 0.0)));
    // window 150 begins 9600 samples after the first
    assert_eq!(level.get(150), Some(&(1000 + 9600 * 8 / 30, 0.5625)));
    assert_eq!(level.get(300), Some(&(1_000_000, 0.0)), "a new stretch after the break");

    let above = given.track("Above threshold").read::<Above>();
    let peaks: Vec<f32> = above.iter().map(|(_, above)| above.peak).collect();
    assert_eq!(peaks.len(), 2, "one in each stretch: {above:?}");
    assert_eq!(peaks.first(), Some(&0.5625));
}
