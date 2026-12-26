//! A film that is damaged or cut off: repaired, opened, read and copied (MOD-27).
#![no_main]

use eventfull_film_trial::damage;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|input: &[u8]| {
    damage(input);
});
