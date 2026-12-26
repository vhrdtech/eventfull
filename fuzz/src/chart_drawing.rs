//! A chart that a module sends: checked, drawn and clicked on (DATA-13).
#![no_main]

use eventfull_chart_trial::drawing;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|input: &[u8]| {
    drawing(input);
});
