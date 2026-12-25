//! The modules as programs of their own.

use std::path::Path;
use std::time::Duration;

use eventfull_module_host::{EndReason, Ended};
use eventfull_program_testkit::Bench;
use eventfull_step_module::value;
use eventfull_table_client::{ReaderProgram, StepProgram};
use eventfull_table_host::RunError;
use eventfull_table_testkit::{Sample, check_readers_program, check_steps, check_steps_program, read_all, run_step};
use eventfull_table_trial::{CountsSettings, faulty_steps, readers};

use crate::{cells, file, request};

const STEPS: &str = env!("CARGO_BIN_EXE_trial_steps");
const READERS: &str = env!("CARGO_BIN_EXE_trial_readers");
const FAULTY: &str = env!("CARGO_BIN_EXE_faulty_steps_program");
const RELAY: &str = env!("CARGO_BIN_EXE_table_relay");

/// The limit of a call that is meant to be reached.
const SHORT: Duration = Duration::from_millis(300);

/// How the program of `bench` ends when its step `id` runs.
fn ended(bench: &Bench<StepProgram>, id: &str) -> Ended {
    let info = faulty_steps().steps().steps.into_iter().find(|info| info.id == id).unwrap();
    match run_step(&bench.program, &info, &request(&info, vec![]), &[cells(1)], 5) {
        Err(RunError::Call(error)) => error.cause().and_then(|cause| cause.downcast_ref::<Ended>()).unwrap().clone(),
        other => panic!("not the end of the program: {other:?}"),
    }
}

#[test]
fn programs_alone_keep_the_contract() {
    check_steps_program(Path::new(STEPS), &[]);
    let file = file();
    check_readers_program(Path::new(READERS), &[Sample { reader: "counts", name: "a.cnt", bytes: &file }], &[]);
}

/// The host's limits and the confinement change nothing for an honest module.
#[test]
fn started_programs_keep_the_contract() {
    let bench = Bench::new(STEPS, RELAY, StepProgram::start);
    check_steps(&bench.program, &[]);
    assert_eq!(bench.end(StepProgram::end).reason, EndReason::Asked);
    let bench = Bench::new(READERS, RELAY, ReaderProgram::start);
    let module = readers();
    let info = &module.readers().readers[0];
    let settings = || vec![value(&CountsSettings::default()).unwrap()];
    let started = read_all(&bench.program, info, "a.cnt", &file(), settings()).unwrap();
    assert_eq!(started, read_all(&module, info, "a.cnt", &file(), settings()).unwrap());
    assert_eq!(bench.end(ReaderProgram::end).reason, EndReason::Asked);
}

#[test]
fn a_step_that_hangs_ends_its_program_at_the_limit() {
    let bench = Bench::new(FAULTY, RELAY, StepProgram::start).map(|program| program.with_answer_max(SHORT));
    let end = ended(&bench, "hangs");
    assert_eq!(end.reason, EndReason::OutOfTime { call: "write", limit: SHORT });
}

#[test]
fn a_step_that_panics_ends_its_program_and_is_told() {
    let bench = Bench::new(FAULTY, RELAY, StepProgram::start);
    let end = ended(&bench, "panics");
    assert_eq!(end.reason, EndReason::ByItself);
    assert!(end.said.contains("the panic of the trial"), "{}", end.said);
}
