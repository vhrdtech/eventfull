//! Unsaved runs driven by the input's operations (CORE-188): never a panic, bounds held, drops counted exactly,
//! reads as pushed or evicted holes, and a save that reads back as the same run written saved from the start.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(m) = eventfull_store_ops::check_unsaved(&eventfull_store_ops::decode_unsaved(data)) {
        panic!("unsaved runs differ from the check: {m:?}");
    }
});
