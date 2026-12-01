//! A memory store and a file store driven by the input's operations: never a panic, and each reads what the model
//! holds.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(m) = eventfull_store_ops::check(&eventfull_store_ops::decode(data)) {
        panic!("a store differs from the model: {m:?}");
    }
});
