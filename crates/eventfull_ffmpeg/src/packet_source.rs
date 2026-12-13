//! Packets a caller holds, such as a track of a tape, read by the decoders without a demuxer and without a copy.

use std::time::Duration;

use eventfull_time::{Tick, Ticks};

use crate::held::PacketBytes;
use crate::params::StreamParams;

/// What a [`PacketSource`] answers where it fails: its own error, kept as the cause.
pub type SourceError = Box<dyn core::error::Error + Send + Sync>;

/// Compressed packets in decode order, with their streams' parameters: what a demuxer gives, from the caller's store.
///
/// [`Pump`](crate::Pump), [`VideoReader`](crate::VideoReader) and [`SoundReader`](crate::SoundReader) open over one
/// as over a file ([`MediaSource::Packets`](crate::MediaSource::Packets)), with the same hardware decode and
/// fallback, and count the same ticks where the packets came from that file ([`origin_ns`](Self::origin_ns)).
///
/// Each packet's bytes are a [`PacketBytes`]: the decoder reads them where they lie, a slice of a mapped file for
/// instance, and the owner lives until the decoder lets go of them.
pub trait PacketSource: Send {
    /// The streams' parameters as they are at the start; each one's `index` is the number its packets name, and its
    /// `kind` says which is the video and which the sound to decode.
    fn streams(&self) -> &[StreamParams];

    /// Nanoseconds of the streams' timestamps (pts × time base) at tick 0 of the media clock: the file's start as
    /// its demuxer saw it, where the packets came from a file.
    // spirit-level: allow(C0033) exact_units stores no i128, and pts × time base in nanoseconds needs 128 bits
    fn origin_ns(&self) -> i128;

    /// How long it is on the media clock, as far as it is known now.
    fn length(&self) -> Option<Ticks>;

    /// Go to `at`: the next packets are those a decode from at or before `at` needs, in decode order. The video
    /// stream starts at the keyframe at or before `at` (an IDR picture where the stream has them), found through the
    /// source's own index, and every other stream at or before `at`. A tick before the start goes to the start.
    ///
    /// Where a stream's parameters at `at` differ from those given last, [`next`](Self::next) gives them again
    /// before that stream's first packet.
    fn seek(&mut self, at: Tick) -> Result<(), SourceError>;

    /// The next packet in decode order, a change of a stream's parameters before the packets it applies to, or
    /// whether more may come.
    fn next(&mut self) -> Result<Next, SourceError>;

    /// Wait until more packets may have come, at most `max`: after [`Next::Pending`], from a source still being
    /// written. A source that does not grow returns at once.
    fn wait(&mut self, max: Duration) -> Result<(), SourceError>;

    /// What it is, for an error's message: a run and its track.
    fn name(&self) -> String;
}

/// What a [`PacketSource`] gives next.
#[derive(Debug)]
pub enum Next {
    /// A packet.
    Packet(HeldPacket),
    /// A stream's parameters changed: they apply to its packets from here on.
    Params(StreamParams),
    /// No packet now; the source is still being written and more may come.
    Pending,
    /// The source ended.
    End,
}

/// A packet of a [`PacketSource`]: its bytes held where they lie, its timestamps and flags as the demuxer gave them.
#[derive(Debug)]
pub struct HeldPacket {
    /// Its stream: the `index` of one of the source's [`StreamParams`].
    pub stream: usize,
    /// Its bytes.
    pub bytes: PacketBytes,
    /// Its presentation timestamp in the stream's time base.
    pub pts: Option<i64>,
    /// Its decode timestamp in the stream's time base.
    pub dts: Option<i64>,
    /// How long it lasts in the stream's time base; 0 where unknown.
    pub duration: i64,
    /// Whether the container marked it as a keyframe.
    pub keyframe: bool,
    /// Its side data, each with FFmpeg's `AVPacketSideDataType` number of its kind; empty for most packets.
    pub side_data: Vec<(u32, Vec<u8>)>,
}
