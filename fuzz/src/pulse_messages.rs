//! The fuzz target `pulse-messages`: `eventfull_pulse::fuzz::messages` over libFuzzer's bytes (AUD-17).
#![no_main]

libfuzzer_sys::fuzz_target!(|input: &[u8]| {
    eventfull_pulse::fuzz::messages(input);
});
