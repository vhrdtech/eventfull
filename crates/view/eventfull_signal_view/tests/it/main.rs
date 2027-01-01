//! eventfull_signal_view's tests: one binary, a module per part.

mod allocs;
mod cursor;
mod lane;
mod model;
mod strip;
mod value;

#[global_allocator]
static COUNTED: eventfull_testalloc::Counting = eventfull_testalloc::Counting;
