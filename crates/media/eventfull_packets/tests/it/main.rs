//! The packet track (TL-124) without FFmpeg: written, read back, sought, followed while written, reopened, its frame index,
//! a stream of segments.
#![expect(clippy::indexing_slicing, reason = "tests index what they built; a wrong index is a failed test")]

mod common;
mod frames;
mod host_map;
mod older;
mod partial;
mod reader;
mod remote;
mod together;
