//! The honest module without a process, and as the test kit sees it.

use std::path::Path;

use eventfull_call_api::CallFaultOwned;
use eventfull_call_api::ClickedOwned;
use eventfull_call_module::value;
use eventfull_call_testkit::{call_of, check_calls, check_calls_program, check_stops, run_call};
use eventfull_call_trial::{EraseSettings, honest};

use crate::HONEST;

#[test]
fn the_honest_module_keeps_the_contract() {
    check_calls(&honest());
    check_calls_program(Path::new(HONEST));
}

#[test]
fn a_call_stopped_anywhere_leaves_nothing() {
    let module = honest();
    let erase = call_of(&module, "erase", ClickedOwned::Nothing);
    check_stops(&module, &erase);
    let ran = run_call(&module, erase);
    assert_eq!(ran.answer.unwrap().said, "4 pages are erased.");
    let texts: Vec<_> = ran.reports.iter().map(|report| report.text.as_str()).collect();
    assert_eq!(texts, ["Page 1 of 4", "Page 2 of 4", "Page 3 of 4", "Page 4 of 4"]);
}

#[test]
fn settings_that_do_not_read_or_fit_are_refused() {
    let module = honest();
    let with = |value: Vec<u8>| {
        let mut call = call_of(&module, "erase", ClickedOwned::Nothing);
        call.settings[0].value = value;
        run_call(&module, call).answer
    };
    let too_many = value(&EraseSettings { pages: 201 }).unwrap().value;
    let why = "pages: There are 200 pages at most.".to_owned();
    assert_eq!(with(too_many), Err(CallFaultOwned::Unfit { why }));
    assert!(matches!(with(vec![]), Err(CallFaultOwned::Unfit { .. })));
}
