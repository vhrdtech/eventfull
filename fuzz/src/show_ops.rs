//! Puts prepared, shown and hidden by one entry, driven by the input's operations (CORE-259): never a panic, and a project
//! as the model says.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(m) = eventfull_store_ops::check_shows(&eventfull_store_ops::decode_shows(data)) {
        panic!("the project differs from the model: {m:?}");
    }
});
