//! What a module's feed says, into a store with recordings, and copied from there (FEED-9).
#![no_main]

use eventfull_module_trial::untrusted_store;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|input: &[u8]| {
    untrusted_store::store(input);
});
