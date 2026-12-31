//! Media packets on tape: the packet track (TL-124).
//!
//! A packet track holds one stream's compressed packets, bit for bit, in decode order: each an item of
//! [`eventfull_core::Packet`] on an events track in a stream file of its own, its start the packet's decode tick, its
//! bytes followed by FFmpeg's input padding. The stream's parameters ride on the first packet a writer puts and on
//! each packet where they change. A frame's id is its stream and its presentation tick.
//!
//! - [PacketTrackDefs]: a packet track's definition and its keys track's, from a [PacketTrackSpec].
//! - [PacketWriter]: one stream's packets onto its track, its keyframes onto the keys track once sealed. A packet is a
//!   [PacketIn], its stream's parameters [`eventfull_core::StreamParamsOwned`].
//! - [PacketReader]: a run's packet tracks in decode order, each packet read where it lies; it seeks through the keys and
//!   follows a run while it is written. [TrackFile] reads one track by item.
//! - [Keys] and [find_frame]: the keyframe index, and a frame id resolved to its item.
//! - [TapeFrames]: a video track's frame index for a player, read on demand from the keys that carry an ordinal.
//! - [LiveTape]: a stream that comes in segments, kept in memory for its last minutes on one timeline whatever its clock does,
//!   and [LiveReader], what a player plays it by.
//! - [Recovered]: after a stop, the keys track made to agree with the packets the stream file kept.
//!
//! The crate links no FFmpeg. `eventfull_packets_ffmpeg` gives FFmpeg's demuxers, encoders and decoders these tracks.

// the FFmpeg side names this crate as another one does
extern crate self as eventfull_packets;

mod defs;
mod error;
pub mod ffmpeg;
mod frames;
mod key_tape;
mod keys;
mod live;
mod params;
mod place;
mod read;
mod reader;
mod recover;
mod replay;
#[cfg(feature = "synth")]
pub mod synth;
mod write;

pub use defs::{FLAG_IDR, FLAG_KEYFRAME, FLAG_SETUP, PacketTrackDefs, PacketTrackSpec, TrackIds, is_item_type, item_type};
pub use error::PacketTrackError;
pub use frames::{Following, GroupReads, Grown, Ready, TapeFrames};
pub use keys::{KeyAt, Keys, find_frame};
pub use live::{Arrived, LIVE_BYTES_MAX, LIVE_HOLE_MAX, LIVE_KEPT, LiveFrames, LiveOptions, LiveReach, LiveReader, LiveSegment, LiveTape};
pub use params::{own_params, own_side_data};
pub use place::REORDER_FRAMES_MAX;
pub use read::{HeldBytes, PacketItem, TrackFile, packet_bytes};
pub use reader::{NextPacket, PacketReader, ReadPacket};
pub use recover::{MissingKey, Recovered};
pub use write::{PacketIn, PacketWriter, Pushed, ToPacket, ticks_of};

use eventfull_store::{EventsChain, EventsOptions};

/// How a packet track is added to a run: in a stream file of its own, its packets final as they come.
pub const PACKETS: EventsOptions = EventsOptions { window: Some(0), chain: EventsChain::Own };

/// How a keys track is added to a run: in the project file, its keys final as they come.
pub const KEYS: EventsOptions = EventsOptions { window: Some(0), chain: EventsChain::Shared };
