//! The frames of a feed: the receiver against a naive model of its tracks (FEED-9).
#![no_main]

use eventfull_module_trial::untrusted_feed;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|input: &[u8]| {
    untrusted_feed::frames(input);
});
