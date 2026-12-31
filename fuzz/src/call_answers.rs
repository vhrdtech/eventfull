//! What a module answers to a call from a menu: its client and the cleaning of the answer, in memory (MOD-31).
#![no_main]

use eventfull_call_trial::answers;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|input: &[u8]| {
    if let Err(hang) = answers(input) {
        panic!("{hang}");
    }
});
