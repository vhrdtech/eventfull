//! What can go wrong writing or reading a packet track.

use core::fmt;

use eventfull_core::{RunId, TrackId};
use eventfull_store::StoreError;
use eventfull_time::Tick;

/// Why a packet track could not be written or read.
#[derive(Debug)]
#[non_exhaustive]
pub enum PacketTrackError {
    /// The store refused or failed. Bytes of another PC that are not here yet, and an error of the link to it, are always
    /// this one, also when a read through the mapping met them: [StoreError::NotHere], [StoreError::Link].
    Store(StoreError),
    /// The track's stream file could not be mapped or read through the mapping.
    Mapped(ww_tape_fs::mapped::MapError),
    /// An item could not be encoded.
    Encode(shrink_wrap::Error),
    /// An item does not decode as a packet or a key: `track`'s item `item`.
    Decode(shrink_wrap::Error),
    /// A packet's bytes cannot be held for a decoder.
    Bytes(eventfull_ffmpeg::PacketBytesError),
    /// A chunk of the track's stream file does not read: its block at `offset`.
    Damaged {
        /// The stream file.
        path: std::path::PathBuf,
        /// Where the chunk's block starts.
        offset: u64,
        /// Why its items' times do not read.
        source: ww_tape::times::TimesError,
    },
    /// A packet's decode tick is before the one of the packet before it: a track holds packets in decode order.
    DecodeOrder {
        /// The packet's decode tick.
        at: Tick,
        /// The decode tick of the packet before it.
        after: Tick,
    },
    /// A packet has no tick: no dts, no pts and no packet before it.
    NoTick,
    /// A tick is past what the track's numbers hold.
    Range,
    /// A stream's origin is past what its setup holds: nanoseconds in an `i64`.
    Origin(core::num::TryFromIntError),
    /// A stream's index is past what a packet track records.
    StreamIndex {
        /// The index.
        index: u64,
        /// Why it does not fit.
        source: core::num::TryFromIntError,
    },
    /// The track is not what is asked of it: no packet track, no keys track, or a track the run does not hold.
    Track {
        /// The run.
        run: RunId,
        /// The track.
        track: TrackId,
        /// What it is not.
        not: &'static str,
    },
}

impl PacketTrackError {
    /// Whether bytes of another PC were away, and nothing else was wrong: the same read may give them later.
    pub fn is_away(&self) -> bool {
        matches!(self, Self::Store(e) if e.is_away())
    }

    /// Whether a store in memory dropped what was read, past its bound: a look at the store again tells what it holds.
    pub fn is_dropped(&self) -> bool {
        matches!(self, Self::Store(StoreError::NoLongerHeld { .. }))
    }
}

impl fmt::Display for PacketTrackError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Store(e) => write!(f, "the store: {e}"),
            Self::Mapped(e) => write!(f, "the packet track's file: {e}"),
            Self::Encode(e) => write!(f, "an item could not be encoded: {e:?}"),
            Self::Decode(e) => write!(f, "an item does not decode: {e:?}"),
            Self::Bytes(e) => write!(f, "a packet's bytes: {e}"),
            Self::Damaged { path, offset, .. } => write!(f, "{}: the chunk at {offset} does not read", path.display()),
            Self::DecodeOrder { at, after } => write!(f, "a packet decoded at tick {} comes after one at {}", at.0, after.0),
            Self::NoTick => f.write_str("a packet has no dts, no pts and no packet before it"),
            Self::Range => f.write_str("a tick is out of range"),
            Self::Origin(_) => f.write_str("a stream's origin is out of range"),
            Self::StreamIndex { index, .. } => write!(f, "stream index {index} is out of range"),
            Self::Track { run, track, not } => write!(f, "track {:#x} of run {run:?} is not {not}", track.0),
        }
    }
}

impl core::error::Error for PacketTrackError {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        match self {
            Self::Store(e) => Some(e),
            Self::Mapped(e) => Some(e),
            Self::Bytes(e) => Some(e),
            Self::Damaged { source, .. } => Some(source),
            Self::Origin(e) | Self::StreamIndex { source: e, .. } => Some(e),
            Self::Encode(_) | Self::Decode(_) | Self::DecodeOrder { .. } | Self::NoTick | Self::Range | Self::Track { .. } => None,
        }
    }
}

impl From<StoreError> for PacketTrackError {
    fn from(e: StoreError) -> Self {
        Self::Store(e)
    }
}

impl From<ww_tape_fs::mapped::MapError> for PacketTrackError {
    fn from(e: ww_tape_fs::mapped::MapError) -> Self {
        match StoreError::of_away(&e) {
            Some(away) => Self::Store(away),
            None => Self::Mapped(e),
        }
    }
}

impl From<eventfull_ffmpeg::PacketBytesError> for PacketTrackError {
    fn from(e: eventfull_ffmpeg::PacketBytesError) -> Self {
        Self::Bytes(e)
    }
}

impl From<PacketTrackError> for eventfull_ffmpeg::FfmpegError {
    fn from(e: PacketTrackError) -> Self {
        Self::Sink(Box::new(e))
    }
}
