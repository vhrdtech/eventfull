//! eventfull_audio_in's tests: one binary, a module per part.
#![expect(clippy::indexing_slicing, reason = "tests index what they built; a wrong index is a failed test")]

mod fake;
mod listen;
mod meter;
mod missing;
mod notice;
mod ring;
mod serve;
mod shared;
mod watch;
mod wire;

use eventfull_testalloc as alloc;

#[global_allocator]
static ALLOCATOR: alloc::Counting = alloc::Counting;
