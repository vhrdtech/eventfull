//! What a job does by the looks of its outputs: the flags of errors and warnings, and a look that cannot be kept.

use std::time::Duration;

use eventfull_module_api::ABOUT_MAX;
use eventfull_pipeline::{Info, Item as _, Look, Module, NoSettings, Pipeline, Severity, Tracks};
use eventfull_pipeline_host::{HostError, Linked};
use eventfull_pipeline_testkit::{Held, Recording, Tape, check_pipeline, job, output};
use eventfull_pipeline_trial::{Number, Seen, TrialSettings, module};
use eventfull_store::describe::{RUN_LOOKS_BYTES_MAX, RUN_LOOKS_MAX};
use eventfull_time::Tick;
use ww_tape::TrackKindOwned;

use crate::PROGRAM;

/// The numbers 0 to 9, one every ten ticks.
fn numbers() -> Recording {
    let number = |n: u16| (Tick(i64::from(n) * 10), Number { value: n });
    Tape::new().items("numbers", (0..10).map(number)).closed()
}

/// The number of each item with flags, as its start says it, and its flags.
fn flagged(track: &Held) -> Vec<(i64, u32)> {
    let flagged = track.items.iter().filter(|item| item.flags != 0);
    flagged.map(|item| (item.span.0 / 10, item.flags)).collect()
}

fn has_flags(track: &Held) -> bool {
    matches!(&track.def.kind, TrackKindOwned::Events(def) if def.flags)
}

#[test]
fn errors_and_warnings_reach_the_store_as_flags_in_the_app_and_as_a_program() {
    let tape = numbers();
    // it compares the flags of every way to run the job too
    let given = check_pipeline(&module(), "judge", &NoSettings {}, (&tape, &[1]), &[true; 3], Some(PROGRAM));
    let judged = given.track("Judged");
    assert_eq!(judged.items.len(), 10, "also the bytes that are no item, without a flag");
    assert_eq!(flagged(judged), [(5, 2), (7, 1)], "a warning is bit 1, an error bit 0");
    assert!(has_flags(judged), "the definition says that items have flags");
    assert_eq!(flagged(given.track("Opened odd")), [(5, 2), (7, 1)], "a track that appears while it runs");
    assert!(flagged(given.track("Opened even")).is_empty());
}

#[test]
fn an_output_without_severities_has_no_flags() {
    let tape = numbers();
    let given = check_pipeline(&module(), "judge", &NoSettings {}, (&tape, &[1]), &[true; 3], None);
    let plain = given.track("Plain");
    assert_eq!((plain.items.len(), flagged(plain)), (10, vec![]));
    assert!(!has_flags(plain));
}

/// An output whose type has a definition that does not read. Its look has severities where `JUDGES`.
struct Undefined<const JUDGES: bool>;

impl<const JUDGES: bool> Pipeline for Undefined<JUDGES> {
    type Settings = NoSettings;

    fn info() -> Info {
        let look = Look::line("{value}");
        let look = if JUDGES {
            look.severity("value", "7", Severity::Error)
        } else {
            look
        };
        let mut ty = Seen::ty().reference();
        ty.bundle = vec![1; 8];
        Info::new("undefined", "Undefined", "Gives items that nothing defines.")
            .takes::<Number>("numbers", "Numbers")
            .gives_type("items", "Items", ty, vec![0xff; 3], Some(look))
    }

    fn start(_settings: NoSettings, _tracks: &Tracks) -> eventfull_pipeline::Result<Self> {
        Ok(Self)
    }
}

#[test]
fn a_definition_is_read_for_severities_alone_and_its_fault_is_told_before_the_start() {
    let request = job("undefined", &NoSettings {}, (&numbers(), &[1]), &[true]);
    let made = || Module::new("org.example.undefined", "Undefined", "1.0.0", "MIT");
    let error = made().pipeline::<Undefined<true>>().check(&request).expect_err("nobody can tell its errors");
    assert!(error.to_string().contains("`items`"), "it names the output: {error}");
    made()
        .pipeline::<Undefined<false>>()
        .check(&request)
        .expect("an output without severities needs nothing read");
}

#[test]
fn no_run_is_left_of_a_job_whose_looks_cannot_be_kept() {
    let tape = numbers();
    let request = job("trial", &TrialSettings::default(), (&tape, &[1, 0]), &[true, false]);
    let store = output();
    // the first thing that a run takes is the look of an output
    let full = tape.runs(&store).with_room(|_| false);
    let error = Linked::begin(&module(), &request, full, || Duration::ZERO).err();
    assert!(matches!(error, Some(HostError::Items(_))), "{error:?}");
    let state = store.project().state();
    assert_eq!(state.runs.len(), 1, "it began a run");
    for run in state.runs.keys() {
        assert!(store.run_state(*run).expect("a run of the store").hidden, "taken back");
        assert!(!store.is_run_open(*run), "nobody writes it");
    }
}

/// What a run adds to a look at most, beside the names that the module's description holds too: the id of the run, the place
/// of the output, the key of its tracks and the lengths.
const ADDED_MAX: usize = 64;

#[test]
fn a_run_holds_the_looks_of_every_description_that_an_app_takes() {
    const { assert!(RUN_LOOKS_BYTES_MAX >= ABOUT_MAX + RUN_LOOKS_MAX * ADDED_MAX, "the limits fit") };
}
