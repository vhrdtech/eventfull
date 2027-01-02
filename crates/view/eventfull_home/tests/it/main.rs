//! The source of a window in the same program.

#![expect(clippy::indexing_slicing, reason = "a test indexes what it made")]

mod costs;
mod far;
mod grants;
mod limits;
mod links;
mod local;
mod pages;
mod rig;

#[global_allocator]
static ALLOCATOR: eventfull_testalloc::Counting = eventfull_testalloc::Counting;
