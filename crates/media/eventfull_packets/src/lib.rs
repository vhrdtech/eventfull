//! Media packets on tape: the packet track (TL-124).
//!
//! A packet track holds one stream's compressed packets, bit for bit, in decode order: each an item of
//! [`eventfull_core::Packet`] on an events track in a stream file of its own, its start the packet's decode tick, its
//! bytes followed by FFmpeg's input padding. The stream's parameters ride on the first packet a writer puts and on
//! each packet where they change. A frame's id is its stream and its presentation tick.
//!
//! - [PacketTrackDefs]: a packet track's definition and its keys track's, from a [PacketTrackSpec].
//! - [PacketWriter]: one stream's packets onto its track, its keyframes onto the keys track once sealed;
//!   [PacketTape] routes a pump's streams ([`PacketSink`](eventfull_ffmpeg::PacketSink)), [EncodedTape] an encoder's
//!   ([`PacketOut`](eventfull_ffmpeg::PacketOut)).
//! - [TapePackets]: a run's packet tracks as a [`PacketSource`](eventfull_ffmpeg::PacketSource): the pump, the
//!   video and sound readers and the player decode from the mapped stream file with no copy, seek through the keys,
//!   and follow a run while it is written.
//! - [Keys] and [find_frame]: the keyframe index, and a frame id resolved to its item.
//! - [TapeFrames]: a video track's frame index for a player, read on demand from the keys that carry an ordinal.
//! - [LiveTape]: a stream that comes in segments, kept in memory for its last minutes on one timeline whatever its clock does,
//!   and [LiveReader], what a player plays it by.
//! - [Recovered]: after a stop, the keys track made to agree with the packets the stream file kept.

mod defs;
mod error;
mod frames;
mod key_tape;
mod keys;
mod live;
mod params;
mod place;
mod read;
mod recover;
mod replay;
mod source;
#[cfg(feature = "synth")]
pub mod synth;
mod write;

pub use defs::{FLAG_IDR, FLAG_KEYFRAME, FLAG_SETUP, PacketTrackDefs, PacketTrackSpec, is_item_type, item_type};
pub use error::PacketTrackError;
pub use frames::{Following, GroupReads, Grown, Ready, TapeFrames};
pub use keys::{KeyAt, Keys, find_frame};
pub use live::{Arrived, LIVE_BYTES_MAX, LIVE_HOLE_MAX, LIVE_KEPT, LiveFrames, LiveOptions, LiveReach, LiveReader, LiveTape};
pub use params::{frame_type, from_tape, to_tape};
pub use read::{HeldBytes, PacketItem, TrackFile};
pub use recover::{MissingKey, Recovered};
pub use source::{TapePackets, TrackIds};
pub use write::{EncodedTape, PacketIn, PacketTape, PacketWriter, Pushed};

use eventfull_store::{EventsChain, EventsOptions};

/// How a packet track is added to a run: in a stream file of its own, its packets final as they come.
pub const PACKETS: EventsOptions = EventsOptions { window: Some(0), chain: EventsChain::Own };

/// How a keys track is added to a run: in the project file, its keys final as they come.
pub const KEYS: EventsOptions = EventsOptions { window: Some(0), chain: EventsChain::Shared };
