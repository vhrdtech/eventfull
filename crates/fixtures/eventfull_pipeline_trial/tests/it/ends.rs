//! How a job ends, and what is seen of it while it runs.

use eventfull_feed_api::HowOwned;
use eventfull_pipeline_testkit::{Recording, Tape, in_turns_with, job, linked, linked_after};
use eventfull_time::Tick;

use eventfull_pipeline_trial::{EXTRA, Number, Short, TrialSettings, module, seen};

fn numbers() -> Recording {
    let number = |n: u16| (Tick(i64::from(n) * 10), Number { value: n });
    Tape::new().items("numbers", (1..=1000).map(number)).closed()
}

fn failure(how: &HowOwned) -> &str {
    match how {
        HowOwned::Failed(why) => why,
        other => panic!("it ended as {other:?}"),
    }
}

#[test]
fn a_failed_job_says_where_and_keeps_what_it_put() {
    let tape = numbers();
    let settings = TrialSettings { fails_at: 700, ..TrialSettings::default() };
    let request = job("trial", &settings, (&tape, &[1, 0]), &[true, false]);
    let mut last = None;
    let given = in_turns_with(&module(), &request, &tape, (1, 1), |_, control| last = Some(control.status())).expect("it runs");
    assert!(failure(&given.how).contains("the test's failure"), "{:?}", given.how);
    assert_eq!(seen(&given, "Seen").len(), 699, "the items before it");
    let status = last.expect("a turn");
    assert!(status.error.is_some(), "the status has it too");
    assert_eq!(status.done.first().map(|done| done.next_item.get()), Some(699));
}

#[test]
fn an_item_before_what_is_complete_is_a_fault() {
    let tape = numbers();
    let settings = TrialSettings { late_at: 700, ..TrialSettings::default() };
    let given = linked(&module(), &job("trial", &settings, (&tape, &[1, 0]), &[true, false]), &tape).expect("it runs");
    assert!(failure(&given.how).contains("hold"), "it names the way out: {:?}", given.how);
}

#[test]
fn a_stop_ends_at_the_next_batch() {
    let tape = numbers();
    let request = job("trial", &TrialSettings::default(), (&tape, &[1, 0]), &[true, false]);
    let given = in_turns_with(&module(), &request, &tape, (10, 1), |turn, control| {
        if turn == 30 {
            control.stop();
        }
    });
    let given = given.expect("it runs");
    assert_eq!(given.how, HowOwned::Cancelled);
    let kept = seen(&given, "Seen").len();
    assert!((1..1000).contains(&kept), "a part of it is kept: {kept}");
}

#[test]
fn a_job_goes_on_after_the_last_item_worked_off() {
    let tape = numbers();
    let request = job("trial", &TrialSettings::default(), (&tape, &[1, 0]), &[true, false]);
    let mut done = Vec::new();
    let first = in_turns_with(&module(), &request, &tape, (10, 1), |turn, control| {
        if turn == 30 {
            control.stop();
            done = control.status().done;
        }
    });
    let rest = linked_after(&module(), &request, &tape, &done).expect("it runs");
    let mut both = seen(&first.expect("it runs"), "Seen");
    both.extend(seen(&rest, "Seen"));
    let whole = linked(&module(), &request, &tape).expect("it runs");
    assert_eq!(both, seen(&whole, "Seen"), "no item twice and none left out");
}

#[test]
fn an_output_switched_on_midway_begins_there() {
    let tape = numbers();
    let request = job("trial", &TrialSettings::default(), (&tape, &[1, 0]), &[true, false]);
    let mut from = None;
    let given = in_turns_with(&module(), &request, &tape, (10, 1), |turn, control| {
        if turn == 30 {
            from = control.switch(EXTRA, true).expect("it can be switched").from;
        }
    });
    let given = given.expect("it runs");
    let from = from.expect("the job had begun").0;
    let (all, extra) = (seen(&given, "Seen"), seen(&given, "Extra"));
    let after: Vec<_> = all.iter().copied().filter(|(start, _)| *start > from).collect();
    assert_eq!(extra, after, "everything after the moment the answer names, and nothing before");
}

#[test]
fn an_item_that_does_not_read_is_counted_and_left_out() {
    // the track says it holds numbers, and one item is cut short
    let item = |n: u16| (Tick(i64::from(n)), Number { value: n });
    let tape = Tape::new()
        .items_as::<Number, Short, _>("numbers", (1..100).map(item), [(Tick(500), Short { value: 1 })])
        .closed();
    let request = job("trial", &TrialSettings::default(), (&tape, &[1, 0]), &[true, false]);
    let mut last = None;
    let given = in_turns_with(&module(), &request, &tape, (7, 1), |_, control| last = Some(control.status())).expect("it runs");
    assert_eq!(given.how, HowOwned::Finished);
    assert_eq!(seen(&given, "Seen").len(), 99);
    let status = last.expect("a turn");
    assert_eq!(status.refused, 1);
    assert!(status.last_refused.is_some(), "it says why");
}
