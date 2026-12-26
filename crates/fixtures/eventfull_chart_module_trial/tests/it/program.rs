//! The modules as programs of their own.

use std::path::Path;
use std::time::Duration;

use eventfull_chart_client::ChartProgram;
use eventfull_chart_host::Failure;
use eventfull_chart_module_trial::{Fault, faulty};
use eventfull_chart_testkit::{Given, check_charts, check_charts_program, draw};
use eventfull_module_host::{EndReason, Ended};
use eventfull_program_testkit::Bench;
use eventfull_table_host::RunError;

use crate::{ask, info};

const CHARTS: &str = env!("CARGO_BIN_EXE_trial_charts");
const FAULTY: &str = env!("CARGO_BIN_EXE_faulty_charts_program");
const RELAY: &str = env!("CARGO_BIN_EXE_chart_relay");

/// The limit of a call that is meant to be reached.
const SHORT: Duration = Duration::from_millis(300);

/// How the program of `bench` ends when it draws the chart of `fault`.
fn ended(bench: &Bench<ChartProgram>, fault: Fault) -> Ended {
    let info = info(faulty().charts(), &fault.id());
    match draw(&bench.program, &info, &ask(&info, 640.0), 50) {
        Err(Failure::Run(RunError::Call(error))) => error.cause().and_then(|cause| cause.downcast_ref::<Ended>()).unwrap().clone(),
        other => panic!("not the end of the program: {other:?}"),
    }
}

#[test]
fn a_program_alone_keeps_the_contract() {
    check_charts_program(Path::new(CHARTS), &Given::default());
}

/// The host's limits and the confinement change nothing for an honest module.
#[test]
fn a_started_program_keeps_the_contract() {
    let bench = Bench::new(CHARTS, RELAY, ChartProgram::start);
    check_charts(&bench.program, &Given::default());
    assert_eq!(bench.end(ChartProgram::end).reason, EndReason::Asked);
}

#[test]
fn a_chart_that_hangs_ends_its_program_at_the_limit() {
    let bench = Bench::new(FAULTY, RELAY, ChartProgram::start).map(|program| program.with_answer_max(SHORT));
    let end = ended(&bench, Fault::Hangs);
    assert!(matches!(end.reason, EndReason::OutOfTime { limit: SHORT, .. }), "{end:?}");
}

#[test]
fn a_chart_that_panics_ends_its_program_and_is_told() {
    let bench = Bench::new(FAULTY, RELAY, ChartProgram::start);
    let end = ended(&bench, Fault::Panics);
    assert_eq!(end.reason, EndReason::ByItself);
    assert!(end.said.contains("the panic of the trial"), "{}", end.said);
}
