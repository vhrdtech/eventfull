//! FFmpeg's side of the packet track.

mod live;
mod params;
mod source;
mod write;

pub use eventfull_packets::{Arrived, LIVE_BYTES_MAX, LIVE_HOLE_MAX, LIVE_KEPT, LiveOptions, LiveReach};
pub use live::{LiveReader, LiveTape};
pub use params::{frame_type, from_tape, to_tape};
pub use source::TapePackets;
pub use write::{EncodedTape, PacketIn, PacketTape};
