//! What an author does wrong with a recording gives a sentence for the person, and no answer that breaks the contract.

use eventfull_feed_api::Limits;
use eventfull_table_trial::{TakeFault, faulty_takes};

use super::host::{Job, all};
use super::in_place;

/// How the job of a reader with `fault` ends.
fn sentence(fault: TakeFault) -> String {
    let job = Job {
        reader: "faulty",
        file: &[0; 100],
        settings: vec![],
        limits: Limits::DEFAULT,
        choose: all,
    };
    in_place(&faulty_takes(fault), 8, &job).expect_err("a faulty reader")
}

#[test]
fn each_fault_of_an_author_gives_a_sentence() {
    let faults = [
        (TakeFault::Forgets, "leaves recording 0 without `Recording::finish`"),
        (TakeFault::ForgetsBetween, "leaves recording 0 without `Recording::finish`"),
        (TakeFault::ForgetsForRows, "leaves recording 0 without `Recording::finish`"),
        (TakeFault::RowsAfter, "all rows come before the first one"),
        (TakeFault::OtherOrder, "recording 1"),
        (TakeFault::Unwanted, "recording 7, which nobody wants"),
        (TakeFault::Skips, "recording 1"),
        (TakeFault::OtherNumbers, "track 1 holds I16 and is given F32"),
        (TakeFault::HalfASample, "within a sample"),
        (TakeFault::ItemsForSamples, "track 1"),
        (TakeFault::SamplesForItems, "track 2"),
        (TakeFault::OtherItems, "track 2 is given a Mark and holds something else"),
        (TakeFault::UnevenColumns, "columns of items for track 2 are not of one length"),
        (TakeFault::ItemWithEnd, "track 2"),
        (TakeFault::NoTrack, "recording 0 has no track 9"),
        (TakeFault::TooMany, "track 1"),
        (TakeFault::TooFew, "track 1"),
        (TakeFault::BackInTime, "track 2"),
        (TakeFault::SamplesBackInTime, "track 1"),
        (TakeFault::StartsItems, "track 2 has no samples"),
        (TakeFault::LosesTooMany, "track 2"),
        (TakeFault::StateTrack, "track 2: a feed carries events, series and banks of signals only"),
        (TakeFault::Idle, "gave nothing"),
        (TakeFault::NoSignal, "track 3: it puts signal 9, which its bank does not have"),
        (TakeFault::WideLevel, "track 3: these are no levels of signal 0"),
        (TakeFault::OtherLevel, "track 3: these are no levels of signal 0"),
        (TakeFault::LastTick, "track 3: signal 0 changes at the last tick there is"),
        (TakeFault::SignalBackInTime, "signal 0 of track 3 changes at tick 3, before tick 9"),
        (TakeFault::BeforeAdvance, "signal 0 of track 3 changes at tick 19, before tick 20"),
        (TakeFault::NeverAdvances, "over 64 MiB of changes wait for `Recording::advance`"),
        (TakeFault::SamplesForBank, "track 3 is a bank of digital signals"),
        (TakeFault::ItemsForBank, "track 3 is a bank of digital signals"),
        (TakeFault::ChangesItems, "track 2 is no bank of digital signals"),
        (TakeFault::AdvancesSamples, "track 1 is no bank of digital signals"),
    ];
    let mut wrong = Vec::new();
    for (fault, part) in faults {
        let said = sentence(fault);
        println!("{fault:?}: {said}");
        if !said.starts_with("The module is faulty: ") || !said.contains(part) || !said.ends_with('.') || said.contains("..") {
            wrong.push(format!("{fault:?}: {said}"));
        }
    }
    assert!(wrong.is_empty(), "not a sentence that says it:\n{}", wrong.join("\n"));
}
