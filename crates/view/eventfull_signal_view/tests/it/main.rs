//! eventfull_signal_view's tests: one binary, a module per part.
#![expect(
    clippy::indexing_slicing,
    clippy::cast_possible_wrap,
    reason = "a test indexes and counts what it built, a few thousand changes; a wrong one is a failed test"
)]

mod allocs;
mod cursor;
mod fine;
mod lane;
mod model;
mod same;
mod scopes;
mod strip;
mod value;

#[global_allocator]
static COUNTED: eventfull_testalloc::Counting = eventfull_testalloc::Counting;
