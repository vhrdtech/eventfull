//! Media by reference: files outside the store, named by path and content.

use exact_units::Ratio64;
use shrink_wrap::prelude::*;

use crate::ids::ContentHash;
use eventfull_time::ClockKey;

/// A media file a run refers to: where it was, what it is, and the clock of a stream's time base.
///
/// The file stays outside the store (A7). Its content hash finds it again after a move.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct MediaRef<'i> {
    /// Path as the producer saw it.
    pub path: &'i str,
    /// File size when the producer saw it.
    pub size_bytes: u64,
    pub content: ContentHash,
    /// Container format (`mp4`, `mkv`, `wav`).
    pub container: &'i str,
    pub streams: RefVec<'i, MediaStream<'i>>,
}

/// One stream of a media file.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct MediaStream<'i> {
    /// Index in the container.
    pub index: UNib32,
    /// Codec name (`h264`, `pcm_s16le`, `opus`).
    pub codec: &'i str,
    /// Seconds per tick of the stream's time base (`1/60000`, `1/48000`).
    pub time_base: Ratio64,
    /// The media clock: origin `MediaStart`, rate the inverse of the time base.
    pub clock: ClockKey,
}

/// A video frame, the item of a frame index track: its presentation tick is the item's start, its duration the span.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash))]
pub struct Frame {
    pub keyframe: bool,
    /// Byte offset of the frame's packet in the file, when the demuxer gives it.
    pub offset: Option<u64>,
}
