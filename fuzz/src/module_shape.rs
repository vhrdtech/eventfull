//! A module's shape file: the reader and the settings models (MOD-7).
#![no_main]

use eventfull_module_trial::settings;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|input: &[u8]| {
    settings(input);
});
