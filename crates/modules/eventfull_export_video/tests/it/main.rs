//! Films written, read back, cut off and copied; other programs read them too where the PC has them.

#![expect(clippy::indexing_slicing, reason = "tests index what they built; a wrong index is a failed test")]
#![expect(clippy::print_stderr, reason = "a test says which program of others the PC lacks")]

mod browser;
mod copy;
mod cut;
mod film;
mod memory;
mod other;
mod scene;

/// Counts what each test holds.
#[global_allocator]
static COUNTING: eventfull_testalloc::Counting = eventfull_testalloc::Counting;
