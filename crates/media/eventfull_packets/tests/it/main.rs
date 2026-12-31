//! The packet track (TL-124): written from a demuxer, read back through its packet source, decoded, sought, followed
//! while written, reopened and recovered.
#![expect(clippy::indexing_slicing, reason = "tests index what they built; a wrong index is a failed test")]

mod common;
mod encoded;
mod follow;
mod frames;
mod gap;
mod host_map;
mod live;
mod older;
mod partial;
mod recover;
mod remote;
mod round_trip;
mod together;
