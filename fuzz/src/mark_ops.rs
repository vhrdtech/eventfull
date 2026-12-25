//! Comments on the clocks of runs that go and come back, driven by the input's operations (CORE-235): never a panic, and
//! each comment on the clock it was put on.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(m) = eventfull_store_ops::check_marks(&eventfull_store_ops::decode_marks(data)) {
        panic!("a comment left its clock: {m:?}");
    }
});
