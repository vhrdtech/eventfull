//! FFmpeg over the packet track: the tracks of `eventfull_packets` written from FFmpeg's packets and given to its decoders.
//!
//! - [PacketTape] routes a pump's streams ([`PacketSink`](eventfull_ffmpeg::PacketSink)), [EncodedTape] an encoder's
//!   ([`PacketOut`](eventfull_ffmpeg::PacketOut)), each to a [`PacketWriter`](eventfull_packets::PacketWriter), which also takes
//!   a [PacketIn] by itself.
//! - [TapePackets]: a run's packet tracks as a [`PacketSource`](eventfull_ffmpeg::PacketSource): the pump, the video and sound
//!   readers and the player decode from the mapped stream file with no copy, seek through the keys, and follow a run while it
//!   is written.
//! - [LiveTape] takes the segments of a live stream, [LiveReader] is what a player plays it by.

mod live;
mod params;
mod source;
mod write;

pub use eventfull_packets::{Arrived, LIVE_BYTES_MAX, LIVE_HOLE_MAX, LIVE_KEPT, LiveOptions, LiveReach};
pub use live::{LiveReader, LiveTape};
pub use params::{frame_type, from_tape, to_tape};
pub use source::TapePackets;
pub use write::{EncodedTape, PacketIn, PacketTape};
