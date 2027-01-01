//! Whose items a track may say it has.

use crate::TakeOne as _;
use std::error::Error;

use eventfull_feed::{News, Receiver, Wrong};
use eventfull_feed_api::{Input, Limits, RunId};
use ww_tape::DescribeOwned;

use super::definitions::changed;
use super::{CLOCK_DEF, RUN, define, inputs, refused};
use crate::made::{EVENTS, made, record, track};

/// The runs that the module is given.
const GIVEN: [RunId; 2] = [
    RunId { record: [2; 16], nonce: 7 },
    RunId { record: [3; 16], nonce: 0x0102_0304_0506_0708 },
];

/// The events track of `owner`.
fn owned_by(owner: [u8; 32]) -> DescribeOwned {
    changed(|def| def.owner = owner)
}

/// `run` in a definition, byte by byte.
fn tape(run: RunId) -> [u8; 32] {
    [run.record.as_slice(), &run.nonce.to_le_bytes(), &[0; 8]].concat().try_into().expect("32 bytes")
}

/// Defines the clock and then `definition`, which must be refused for its owner. The text of the cause.
fn refused_for_owner(r: &mut Receiver, definition: &DescribeOwned) -> String {
    r.take_one(define(record(&made().definitions[CLOCK_DEF]))).expect("the clock");
    let fault = refused(r, define(record(definition)));
    assert!(matches!(fault.why, Wrong::Content(_)), "{fault}");
    assert_eq!(fault.track, Some(track(EVENTS)), "the track is named");
    fault.source().expect("a cause").to_string()
}

/// Defines the clock and then `definition`, which must be news.
fn taken(r: &mut Receiver, definition: &DescribeOwned) {
    r.take_one(define(record(&made().definitions[CLOCK_DEF]))).expect("the clock");
    let news = r.take_one(define(record(definition))).expect("a run that the attach names");
    assert_eq!(news, Some(News::Define(Box::new(definition.clone()))), "it is given as it came");
}

fn output(inputs: &[RunId]) -> Receiver {
    let mut r = Receiver::new(Limits::DEFAULT);
    r.begin_output(RUN, inputs);
    r
}

/// Owners that are none of the runs of the attach: other runs, those that differ in one part, and what is no run.
fn strangers() -> Vec<[u8; 32]> {
    let other = |run| tape(RunId { nonce: 99, ..run });
    let mut no_run = tape(GIVEN[0]);
    no_run[31] = 1;
    let record = RunId { record: [4; 16], ..GIVEN[0] };
    vec![other(RUN), other(GIVEN[0]), tape(record), no_run, [1; 32]]
}

#[test]
fn an_output_is_of_its_run_or_of_an_input() {
    for owner in [[0; 32], tape(RUN), tape(GIVEN[0]), tape(GIVEN[1])] {
        taken(&mut output(&GIVEN), &owned_by(owner));
    }
    for owner in strangers() {
        let why = refused_for_owner(&mut output(&GIVEN), &owned_by(owner));
        let hex = owner.iter().fold(String::new(), |hex, b| format!("{hex}{b:02x}"));
        assert_eq!(
            why,
            format!("its owner {hex} is neither the run of the output nor that of an input"),
            "the owner is named"
        );
    }
    let why = refused_for_owner(&mut output(&[]), &owned_by(tape(GIVEN[0])));
    assert!(why.contains("nor that of an input"), "a module without inputs: {why}");
}

#[test]
fn the_inputs_of_the_last_attach_count_after_a_resume() {
    let definition = owned_by(tape(GIVEN[0]));
    let mut r = output(&GIVEN);
    taken(&mut r, &definition);
    r.begin_output(RUN, &GIVEN);
    taken(&mut r, &definition);
    // the definition is the one of before, and the run it names is no input any more
    r.begin_output(RUN, &GIVEN[1..]);
    refused_for_owner(&mut r, &definition);
    // nor does the track become one of another run
    r.begin_output(RUN, &GIVEN[1..]);
    r.take_one(define(record(&made().definitions[CLOCK_DEF]))).expect("the clock");
    let fault = refused(&mut r, define(record(&owned_by(tape(GIVEN[1])))));
    assert!(matches!(fault.why, Wrong::Redefined), "{fault}");
    r.begin_output(RUN, &GIVEN);
    taken(&mut r, &definition);
}

#[test]
fn an_input_of_a_later_attach_may_be_named() {
    let mut r = output(&GIVEN[..1]);
    r.begin_output(RUN, &GIVEN);
    taken(&mut r, &owned_by(tape(GIVEN[1])));
}

#[test]
fn an_owner_is_looked_at_also_in_a_definition_sent_again() {
    let mut r = output(&GIVEN);
    let definition = owned_by(tape(GIVEN[0]));
    taken(&mut r, &definition);
    assert_eq!(r.take_one(define(record(&definition))).expect("the same again"), None, "no news");
    let why = refused_for_owner(&mut r, &owned_by([1; 32]));
    assert!(why.starts_with("its owner 0101"), "for its owner, before it is compared: {why}");
}

#[test]
fn a_track_of_an_input_is_of_its_run() {
    // the other track is of another run, which counts for that one only
    let attach = |r: &mut Receiver| {
        let [events, iq] = inputs();
        r.begin_inputs(&[events, Input { run: GIVEN[0], ..iq }]);
    };
    for owner in [[0; 32], tape(RUN)] {
        let mut r = Receiver::new(Limits::DEFAULT);
        attach(&mut r);
        taken(&mut r, &owned_by(owner));
    }
    for owner in strangers().into_iter().chain([tape(GIVEN[0])]) {
        let mut r = Receiver::new(Limits::DEFAULT);
        attach(&mut r);
        let why = refused_for_owner(&mut r, &owned_by(owner));
        assert!(why.ends_with("is not the run of the input"), "{why}");
    }
}
