//! Pulses into bursts.

use eventfull_example_pipeline::{Burst, BurstSettings, Pause, Pulse, module};
use eventfull_pipeline_testkit::{Tape, check_pipeline, job, linked};
use eventfull_time::Tick;
use exact_units::Micros;

use crate::PROGRAM;

/// Pulses of 10 us every 50 us, and every `len` of them a pause of 1 ms.
fn pulses(count: u16, len: u16) -> impl Iterator<Item = (std::ops::Range<Tick>, Pulse)> {
    (0..count).map(move |n| {
        let start = i64::from(n) * 50_000 + i64::from(n / len) * 1_000_000;
        (Tick(start)..Tick(start + 10_000), Pulse { height: n })
    })
}

#[test]
fn pulses_with_short_pauses_are_one_burst() {
    let tape = Tape::new().items("pulses", pulses(1000, 300)).closed();
    let given = check_pipeline(&module(), "bursts", &BurstSettings::default(), (&tape, &[1]), &[true, true], Some(PROGRAM));
    let bursts = given.track("Bursts").read::<Burst>();
    let end = |n: i64| n * 50_000 + (n / 300) * 1_000_000 + 10_000;
    assert_eq!(bursts.len(), 4, "{bursts:?}");
    assert_eq!(bursts.first(), Some(&((0, end(299)), Burst { pulses: 300, height: 299 })));
    assert_eq!(bursts.last(), Some(&((end(900) - 10_000, end(999)), Burst { pulses: 100, height: 999 })));
    let pauses = given.track("Pauses").read::<Pause>();
    assert_eq!(pauses.first(), Some(&((end(299), end(300) - 10_000), Pause { after: 0 })));
    assert_eq!(pauses.len(), 3, "one between two bursts each");
}

#[test]
fn no_burst_goes_on_over_a_gap() {
    // one long burst, but for the pulses that the copy misses
    let tape = Tape::new().items("pulses", pulses(1000, 1000)).closed().with_gaps(1);
    let settings = BurstSettings { pause_max: Micros::new(1_000_000) };
    let request = job("bursts", &settings, (&tape, &[1]), &[true, true]);
    let given = linked(&module(), &request, &tape).expect("the job runs");
    let bursts = given.track("Bursts").read::<Burst>();
    assert!(bursts.len() > 1, "{bursts:?}");
    for ((start, end), burst) in &bursts {
        let whole = (end - start - 10_000) / 50_000 + 1;
        assert_eq!(i64::from(burst.pulses), whole, "no pulse is missing in the burst at {start}");
    }
    assert!(given.track("Pauses").items.is_empty(), "nobody knows how long these pauses are");
}

#[test]
fn an_output_that_is_off_stays_empty() {
    let tape = Tape::new().items("pulses", pulses(100, 10)).closed();
    let given = check_pipeline(&module(), "bursts", &BurstSettings::default(), (&tape, &[1]), &[true, false], Some(PROGRAM));
    assert_eq!(given.track("Bursts").items.len(), 10);
    assert!(given.track("Pauses").items.is_empty(), "nobody asked for the pauses");
}
