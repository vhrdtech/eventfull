//! Track definitions: what a track is, on which clock, and what its items or samples are.

use shrink_wrap::prelude::*;

#[cfg(feature = "std")]
use crate::ids::TrackIdentityOwned;
use crate::ids::{ContentHash, TrackIdentity};
use eventfull_time::{ClockKey, Period, Tick};
use ww_tape::TypeRef;
#[cfg(feature = "std")]
use ww_tape::TypeRefOwned;

/// One track of a result.
///
/// The identity, clock, item type, label and stickiness are those ww_tape's `TrackDef` has; the [kind](Self::kind)
/// is what eventfull adds.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct TrackDef<'i> {
    pub identity: TrackIdentity<'i>,
    /// The clock the track's ticks count.
    pub clock: ClockKey,
    /// A name for people (`link[1].rx.frames`); readers go by the identity.
    pub label: &'i str,
    /// A reader joining late gets the newest item: state, read with "last at or before" (CORE-55).
    pub sticky: bool,
    pub kind: TrackKind<'i>,
}

/// How a track's items are stored.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq), ww_repr = u4)]
pub enum TrackKind<'i> {
    /// Items with a start tick, an optional end and flags, and a payload. Clock maps are event tracks of
    /// [MapSegment](crate::MapSegment)s, video frame indexes of [Frame](crate::Frame)s.
    Events(EventsDef<'i>),
    /// Samples at an exact period, no time per sample.
    Series(SeriesDef<'i>),
}

/// An events track.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct EventsDef<'i> {
    /// The payload type, from its bundle.
    pub item: TypeRef<'i>,
    pub ends: Ends,
    /// Items carry a `u32` flags word (severity in its low bits, CORE-57), which summaries OR together.
    pub flags: bool,
}

/// Whether events have an end.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = u4)]
pub enum Ends {
    /// Every item is an instant.
    Instants,
    /// Items are spans `[start, end)`; an instant among them has `end == start`.
    Spans,
}

/// A fixed-rate series: scalar or vector samples of one element type.
///
/// Sample `i` of a segment is at `start + (i - first_index) · period` ticks; [SeriesSegment]s start the series and
/// every gap or restart.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct SeriesDef<'i> {
    pub element: Element,
    /// Values per sample, 1 for a scalar series.
    pub channels: UNib32,
    pub period: Period,
    /// How samples are stored: as the device sends them, converted on read (Q40).
    pub format: SampleFormat,
    /// Summaries the writer builds; empty for none (a wide vector series, R9).
    pub summaries: RefVec<'i, Summary>,
    /// The samples are in a media file's stream and decoded on demand, not in the store.
    pub media: Option<MediaStreamRef>,
}

/// The logical type of one value of a sample.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = u4)]
pub enum Element {
    I8,
    I16,
    I32,
    I64,
    U8,
    U16,
    U32,
    U64,
    F32,
    F64,
    /// An I/Q pair of `i16`.
    ComplexI16,
    /// An I/Q pair of `f32`.
    ComplexF32,
    /// A bit, 8 per byte.
    Bool,
}

/// How the values of a sample are laid out in storage.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = u4)]
pub enum SampleFormat {
    /// The element type, little endian, channels interleaved.
    Native,
    /// The element type, big endian, channels interleaved.
    BigEndian,
    /// `bits` per value, LSB first, channels interleaved; a value widens to the element type on read.
    Packed { bits: u8, signed: bool },
}

/// A summary a series writer builds per node of samples and channel. Every one merges two nodes into their parent
/// without the raw samples.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = u4)]
pub enum Summary {
    Min,
    Max,
    /// Sum as `f64`, mean is sum over count.
    Sum,
    /// Sum of squares as `f64`, for RMS.
    SumOfSquares,
    /// Count of clipped samples (at the element's minimum or maximum).
    Clipped,
    /// Count of NaN samples of a float series.
    NotANumber,
    /// For complex samples: mean and maximum of |IQ|².
    Power,
}

/// Where a series' samples are in a media file: the [MediaRef](crate::MediaRef) by its content hash, and the stream.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash))]
pub struct MediaStreamRef {
    pub media: ContentHash,
    pub stream: UNib32,
}

/// The start of a series, or of the next stretch after a gap or a restart: the tick of the segment's first sample and
/// its index. Indexes never go back; a restart starts a new segment on the new clock's track.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash))]
pub struct SeriesSegment {
    pub start: Tick,
    pub first_index: u64,
}
