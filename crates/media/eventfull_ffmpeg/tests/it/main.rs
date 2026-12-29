//! eventfull_ffmpeg over synthetic recordings: the range reader's frames and sound, and the contracts it implements.

mod broken;
mod contracts;
mod from;
mod grid;
mod held;
mod index;
mod memory;
mod mux;
mod outs;
mod packets;
mod read;
mod refused;
mod render;
mod wav;
mod write;

#[global_allocator]
static ALLOCATOR: eventfull_testalloc::Counting = eventfull_testalloc::Counting;
