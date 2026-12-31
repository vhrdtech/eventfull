//! The example call as an app makes it.
#![expect(clippy::unwrap_used, reason = "a helper of a test fails the test")]

use std::path::Path;

use eventfull_call_module::api::{CallFaultOwned, ClickedOwned};
use eventfull_call_module::module_api::FitsOwned;
use eventfull_call_module::time::{Clock, ClockKey, ClockOrigin, Rate, Tick, TickSpan};
use eventfull_call_testkit::{call_of, check_calls, check_calls_program, check_stops, run_call};
use eventfull_example_call::module;
use exact_units::Magnitude;

#[test]
fn the_call_keeps_the_contract() {
    check_calls(&module());
}

#[test]
fn the_program_keeps_the_contract() {
    check_calls_program(Path::new(env!("CARGO_BIN_EXE_selection_call")));
}

/// Spans in milliseconds.
fn selection(spans: &[(i64, i64)]) -> ClickedOwned {
    let clock = Clock::with_tick_resolution(ClockKey(1), ClockOrigin::Boot, Rate::new(Magnitude::pow10(3)), String::new()).unwrap();
    ClickedOwned::Selection {
        track: FitsOwned::Series { elements: vec![] },
        clock: (&clock).try_into().unwrap(),
        spans: spans.iter().map(|(start, end)| TickSpan::new(Tick(*start), Tick(*end)).unwrap()).collect(),
    }
}

#[test]
fn a_selection_is_measured() {
    let module = module();
    let call = call_of(&module, "measure", selection(&[(0, 20), (50, 55)]));
    let ran = run_call(&module, call.clone());
    assert_eq!(ran.answer.unwrap().said, "2 spans, 25 ms in all.");
    assert_eq!(ran.reports.len(), 1);
    check_stops(&module, &call);
}

#[test]
fn a_click_without_a_selection_is_refused() {
    let module = module();
    let call = call_of(&module, "measure", ClickedOwned::Nothing);
    assert!(matches!(run_call(&module, call).answer, Err(CallFaultOwned::Unfit { .. })));
}
