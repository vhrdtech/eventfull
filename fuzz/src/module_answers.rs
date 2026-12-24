//! What a module sends to the host: the trial contract's client, in memory (MOD-7).
#![no_main]

use eventfull_module_trial::answers;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|input: &[u8]| {
    if let Err(hang) = answers(input) {
        panic!("{hang}");
    }
});
