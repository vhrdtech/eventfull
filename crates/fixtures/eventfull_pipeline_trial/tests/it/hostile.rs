//! Wrong modules: each fault has a name, and the app goes on.

use std::time::Duration;

use eventfull_feed::{Fault, ReadError, Wrong};
use eventfull_feed_api::{Bad, HowOwned};
use eventfull_pipeline::NoSettings;
use eventfull_pipeline_api::{Breach, RequestOwned, What};
use eventfull_pipeline_host::HostError;
use eventfull_pipeline_testkit::{
    ModuleFault, Outcome, Program, Recording, Tape, check_module, check_pipeline, in_program, job, linked, module_fault,
};
use eventfull_time::Tick;
use ww_tape::SeriesError;

use eventfull_pipeline_trial::hostile::{Lie, careless};
use eventfull_pipeline_trial::{Number, TrialSettings, module, seen};

use crate::PROGRAM;

/// The module that breaks the contract.
const HOSTILE: Program<'_> = Program {
    module: env!("CARGO_BIN_EXE_hostile_pipeline"),
    relay: PROGRAM.relay,
};
/// Longer than any call takes on a busy PC: only a hang reaches it.
const PATIENCE: Duration = Duration::from_secs(60);
/// Items of the recording.
const ITEMS: u16 = 1000;

fn numbers() -> Recording {
    let number = |n: u16| (Tick(i64::from(n) * 10), Number { value: n });
    Tape::new().items("numbers", (1..=ITEMS).map(number)).closed()
}

/// A job of the pipeline that does `lie`.
fn lying(lie: Lie, tape: &Recording) -> RequestOwned {
    job(lie.id(), &NoSettings {}, (tape, &[1]), &[true, true])
}

/// The fault that the check finds in the pipeline that does `lie`. This program works on after it.
fn found(lie: Lie, patience: Duration) -> ModuleFault {
    let tape = numbers();
    let fault = module_fault(HOSTILE, &lying(lie, &tape), &tape, patience).expect_err("the module breaks the contract");
    works_on(&tape);
    fault
}

/// Checks that a right module still runs in this program and beside it.
fn works_on(tape: &Recording) {
    let request = job("trial", &TrialSettings::default(), (tape, &[1, 0]), &[true, false]);
    let given = in_program(PROGRAM, &request, tape).expect("the next job runs");
    assert_eq!(given.how, HowOwned::Finished);
    assert_eq!(seen(&given, "Seen").len(), usize::from(ITEMS));
}

/// What the pipeline `id` of the careless module makes of the numbers, checked in every way.
fn checked(id: &str) -> Outcome {
    let tape = numbers();
    check_pipeline(&careless(), id, &NoSettings {}, (&tape, &[1]), &[true], None)
}

/// Why the pipeline `id` of the careless module fails.
fn failure(id: &str) -> String {
    let tape = numbers();
    let given = linked(&careless(), &job(id, &NoSettings {}, (&tape, &[1]), &[true]), &tape).expect("it runs");
    works_on(&tape);
    match given.how {
        HowOwned::Failed(why) => why,
        other => panic!("it ended as {other:?}"),
    }
}

#[test]
fn a_module_of_the_kit_keeps_the_contract() {
    let tape = numbers();
    let request = job("trial", &TrialSettings::default(), (&tape, &[1, 0]), &[true, true]);
    assert_eq!(check_module(PROGRAM, &request, &tape), HowOwned::Finished);
}

#[test]
fn a_job_that_fails_is_no_breach_of_the_contract() {
    let tape = numbers();
    let settings = TrialSettings { fails_at: 700, ..TrialSettings::default() };
    let request = job("trial", &settings, (&tape, &[1, 0]), &[true, false]);
    let how = check_module(PROGRAM, &request, &tape);
    assert!(matches!(&how, HowOwned::Failed(why) if why.contains("the test's failure")), "{how:?}");
}

#[test]
fn the_hostile_module_is_right_but_for_its_lies() {
    let tape = numbers();
    assert_eq!(check_module(HOSTILE, &lying(Lie::None, &tape), &tape), HowOwned::Finished);
}

#[test]
fn a_plan_that_differs_from_the_info_is_named() {
    let fault = found(Lie::PlanUnlikeInfo, PATIENCE);
    assert!(matches!(fault, ModuleFault::Plan(Breach::Unfit(What::Track))), "{fault:?}");
    assert!(fault.to_string().contains("the plan does not fit what the pipeline says about itself"), "{fault}");
}

#[test]
fn a_start_with_another_plan_than_the_check_is_named() {
    let fault = found(Lie::AnotherPlan, PATIENCE);
    assert!(matches!(fault, ModuleFault::OtherPlan), "{fault:?}");
}

#[test]
fn a_track_that_was_not_planned_is_named() {
    let fault = found(Lie::TrackNotPlanned, PATIENCE);
    assert!(matches!(fault, ModuleFault::NotPlanned(_)), "{fault:?}");
    assert!(fault.to_string().contains("was not planned"), "{fault}");
}

#[test]
fn samples_off_the_grid_are_named() {
    let fault = found(Lie::OffTheGrid, PATIENCE);
    let ModuleFault::Feed(error) = &fault else { panic!("{fault:?}") };
    let ReadError::Fault(Fault { why, item, .. }) = &**error else {
        panic!("{fault:?}")
    };
    assert!(matches!(why, Wrong::Grid(SeriesError::GridTooClose { .. })), "{fault:?}");
    assert_eq!(item.map(|item| item.get()), Some(100), "the first of them: {fault}");
}

#[test]
fn more_than_64_mib_in_one_batch_is_named() {
    let fault = found(Lie::TooLarge, PATIENCE);
    let ModuleFault::Feed(error) = &fault else { panic!("{fault:?}") };
    let ReadError::Fault(Fault { why: Wrong::Frame(Bad::TooLarge { at_most, .. }), .. }) = &**error else {
        panic!("{fault:?}")
    };
    assert_eq!(*at_most, 64 << 20);
    assert!(fault.to_string().contains("67108864"), "the sentence has the limit: {fault}");
}

#[test]
fn a_status_about_unknown_tracks_is_named() {
    let fault = found(Lie::StatusOfUnknown, PATIENCE);
    assert!(matches!(fault, ModuleFault::Status(Breach::NoPlace(What::Position))), "{fault:?}");
}

#[test]
fn silence_is_named() {
    // This module never sends anything, so every patience ends the same way, and none is the shortest. That a slow module is
    // not silent is a test of the kit, by a clock of its own.
    let fault = found(Lie::Silent, Duration::ZERO);
    assert!(matches!(fault, ModuleFault::Silent { .. }), "{fault:?}");
    assert!(fault.to_string().contains("the module is silent"), "{fault}");
}

#[test]
fn an_end_without_a_finish_is_named() {
    let fault = found(Lie::NoFinish, PATIENCE);
    assert!(matches!(fault, ModuleFault::Unfinished), "{fault:?}");
}

#[test]
fn an_app_ends_the_job_of_a_module_that_lies() {
    let tape = numbers();
    let run = |lie| in_program(HOSTILE, &lying(lie, &tape), &tape).expect_err("the job cannot end well");
    let plan = run(Lie::PlanUnlikeInfo);
    assert!(matches!(plan, HostError::Module(Breach::Unfit(What::Track))), "{plan:?}");
    for lie in [Lie::OffTheGrid, Lie::TooLarge, Lie::NoFinish] {
        let error = run(lie);
        assert!(matches!(error, HostError::Program(_)), "{lie:?}: {error:?}");
    }
    works_on(&tape);
}

#[test]
#[ignore = "MOD-20: Remote takes a track that was not planned"]
fn an_app_refuses_a_track_that_was_not_planned() {
    let tape = numbers();
    let given = in_program(HOSTILE, &lying(Lie::TrackNotPlanned, &tape), &tape);
    assert!(given.is_err(), "the run of the person has a track that nobody planned: {given:?}");
    works_on(&tape);
}

#[test]
#[should_panic(expected = "the module is silent")]
fn a_silent_module_fails_the_check_with_a_sentence() {
    let tape = numbers();
    let fault = module_fault(HOSTILE, &lying(Lie::Silent, &tape), &tape, Duration::ZERO).expect_err("it is silent");
    panic!("{fault}");
}

#[test]
#[should_panic(expected = "the pipeline uses a random number")]
fn a_pipeline_with_a_random_number_fails_the_check() {
    checked("random");
}

#[test]
#[should_panic(expected = "the result depends on how many items a batch has")]
fn a_pipeline_whose_result_hangs_on_the_batch_size_fails_the_check() {
    checked("batch_size");
}

#[test]
#[should_panic(expected = "with items missing (seed 1): the result depends on how many items a batch has")]
fn a_pipeline_that_counts_batches_at_a_gap_fails_the_check() {
    checked("batches_at_gap");
}

#[test]
#[should_panic(expected = "with items missing (seed 1): the pipeline cannot go on after a gap")]
fn a_pipeline_that_fails_at_a_gap_fails_the_check() {
    checked("fails_at_gap");
}

#[test]
fn a_right_pipeline_passes_over_a_recording_with_samples_and_gaps() {
    let period = ww_tape::Ratio64::new(10, 1).expect("a period");
    let number = |n: u16| (Tick(i64::from(n) * 100), Number { value: n });
    let iq = vec![7_i16; 5000];
    let tape = Tape::new()
        .items("numbers", (1..=ITEMS).map(number))
        .samples("iq", 2, period, &[(Tick(0), iq.clone()), (Tick(50_000), iq)])
        .closed();
    let settings = TrialSettings::default();
    let given = check_pipeline(&module(), "trial", &settings, (&tape, &[1, 1]), &[true, false], Some(PROGRAM));
    assert_eq!(seen(&given, "Seen").len(), usize::from(ITEMS) + 5000);
    let gappy = tape.with_gaps(1);
    let request = job("trial", &settings, (&gappy, &[1, 1]), &[true, false]);
    let less = linked(&module(), &request, &gappy).expect("it runs");
    assert!(seen(&less, "Seen").len() < usize::from(ITEMS) + 5000, "the copy misses some");
}

#[test]
fn samples_off_the_grid_end_a_job_of_the_kit_with_a_sentence() {
    let why = failure("off_the_grid");
    assert!(why.contains("go on at tick"), "{why}");
}

#[test]
fn more_than_64_mib_in_one_batch_end_a_job_of_the_kit_with_a_sentence() {
    let why = failure("too_much");
    assert!(why.contains("more than 64 MiB at once"), "{why}");
}
