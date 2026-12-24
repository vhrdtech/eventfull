//! The blocks of a feed: one block, changed and stamped with the right checksums, through the receiver (FEED-9).
#![no_main]

use eventfull_module_trial::untrusted_feed;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|input: &[u8]| {
    untrusted_feed::blocks(input);
});
