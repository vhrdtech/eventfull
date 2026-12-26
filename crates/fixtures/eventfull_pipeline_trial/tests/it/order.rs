//! What a pipeline sees, and in which order.

use eventfull_pipeline_testkit::{Tape, check_pipeline};
use eventfull_time::Tick;
use ww_tape::Ratio64;

use crate::PROGRAM;
use eventfull_pipeline_trial::{Number, TrialSettings, module, seen};

/// Numbers from `first` on, one every `step` ticks.
fn numbers(first: u16, step: i64, count: u16) -> impl Iterator<Item = (Tick, Number)> {
    (0..count).map(move |n| (Tick(i64::from(first) + i64::from(n) * step), Number { value: first + n }))
}

#[test]
fn items_of_several_inputs_come_in_order_of_time() {
    let tape = Tape::new()
        .items("slow", numbers(1, 70, 100))
        .items("fast", numbers(1000, 3, 2000))
        .items("empty", std::iter::empty::<(Tick, Number)>())
        .closed();
    let given = check_pipeline(&module(), "trial", &TrialSettings::default(), (&tape, &[3, 0]), &[true, true], Some(PROGRAM));
    let all = seen(&given, "Seen");
    assert_eq!(all.len(), 2100, "every item came");
    assert!(all.is_sorted_by_key(|(start, _)| *start), "in order of time");
    assert_eq!(seen(&given, "Extra"), all, "both outputs have the same");
}

#[test]
fn items_and_samples_come_in_order_and_a_break_is_told_once() {
    let iq = |first: i16, count: i16| (first..first + count).flat_map(|n| [n, 0]).collect::<Vec<i16>>();
    let ten = Ratio64::new(10, 1).expect("a period");
    let tape = Tape::new()
        .items("numbers", numbers(5000, 100, 50))
        .samples("iq", 2, ten, &[(Tick(0), iq(1, 500)), (Tick(1_000_000), iq(2000, 300))])
        .closed();
    let given = check_pipeline(&module(), "trial", &TrialSettings::default(), (&tape, &[1, 1]), &[true, true], Some(PROGRAM));
    let all = seen(&given, "Seen");
    assert_eq!(all.len(), 850, "every item and sample came");
    assert_eq!(all.get(849), Some(&(1_002_990, 2299)));
    let breaks = seen(&given, "Extra").into_iter().filter(|(_, value)| *value == 0xffff).count();
    assert_eq!(breaks, 1, "one break, however the samples are cut");
}
