//! Media: files outside the store named by path and content, frame index items, and the packet track's packets and keys.

use exact_units::Ratio64;
use shrink_wrap::prelude::*;

use crate::ids::{ContentHash, RunId};
use eventfull_time::{ClockKey, Tick};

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

/// A compressed packet of one stream, a video or a sound frame: the item of a packet track (TL-124).
///
/// A packet track holds one stream's packets in decode order. An item's start is the packet's decode tick on the media
/// clock (its dts, else its pts, else the tick of the packet before it), its end the start plus its duration. Its
/// presentation tick, [frame](Self::frame), is with its stream the frame's id.
///
/// The bytes are kept as the source had them, followed by FFmpeg's 64 zero bytes of input padding, so a decoder reads
/// them where they lie.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct Packet<'i> {
    /// Its presentation timestamp in the stream's time base, as the source has it.
    pub pts: Option<i64>,
    /// Its decode timestamp in the stream's time base, as the source has it.
    pub dts: Option<i64>,
    /// How long it lasts in the stream's time base; 0 where the source does not say.
    pub duration: i64,
    /// Its presentation tick on the media clock: with its stream, the frame's id. None where it has no pts.
    pub frame: Option<Tick>,
    pub frame_type: FrameType,
    /// Whether the container marks it as a keyframe: an IDR picture, or a recovery point.
    pub keyframe: bool,
    /// The item number of the IDR picture its group starts at, its own for an IDR; None before the track's first IDR
    /// and for a stream that is not video.
    pub group: Option<u64>,
    /// The item number of the packet that carries the stream's setup in force for this one: its own where it carries
    /// [setup](Self::setup).
    pub setup_item: u64,
    /// The stream's setup: on the first packet of a run's track, and where the stream's parameters change.
    pub setup: Option<StreamSetup<'i>>,
    /// Its side data, each with FFmpeg's `AVPacketSideDataType` number of its kind.
    pub side_data: RefVec<'i, SideData<'i>>,
    /// Its bytes, then [PACKET_PADDING] zero bytes.
    pub padded: RefVec<'i, u8>,
}

/// Zero bytes after a [Packet]'s bytes: FFmpeg's input padding, which its bitstream readers may read.
pub const PACKET_PADDING: usize = 64;

/// The path [type_ref](crate::type_ref) names [Packet] by: a packet track's item type.
pub const PACKET_PATH: &str = "Packet";

/// The path [type_ref](crate::type_ref) names [Key] by: a keys track's item type.
pub const KEY_PATH: &str = "Key";

/// What a decoder needs before a stream's packets: its parameters, and where its timestamps put tick 0.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct StreamSetup<'i> {
    /// Nanoseconds of the stream's timestamps (pts × time base) at tick 0 of the media clock.
    // spirit-level: allow(C0033) saved data: the wire shape of StreamSetup keeps the field's name and type
    pub origin_ns: i64,
    pub params: StreamParams<'i>,
}

/// A stream's parameters: its codec, the codec's setup bytes and what its packets decode to.
///
/// Numbers that name a codec property (colour, field order) are FFmpeg's, which follow ITU-T H.273 where it has one;
/// codecs and formats go by FFmpeg's names.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct StreamParams<'i> {
    /// The stream's index in its source.
    pub index: u32,
    pub kind: StreamKind,
    /// The codec by FFmpeg's name: `h264`, `aac`, `mjpeg`.
    pub codec: &'i str,
    /// The container's tag of the codec, 0 where none.
    pub codec_tag: u32,
    /// The time base of the packets' timestamps and durations.
    pub time_base: Ratio32,
    /// The codec's setup bytes: H.264's SPS and PPS, AAC's AudioSpecificConfig; empty where none.
    pub extradata: RefVec<'i, u8>,
    /// Bits a second, 0 where unknown.
    pub bit_rate: i64,
    /// Bits a coded sample, 0 where unknown.
    pub bits_per_coded_sample: i32,
    /// Bits a sample before coding, 0 where unknown.
    pub bits_per_raw_sample: i32,
    /// The codec's profile, FFmpeg's number; negative where unknown.
    pub profile: i32,
    /// The codec's level; negative where unknown.
    pub level: i32,
    /// The stream's own side data (a display matrix).
    pub side_data: RefVec<'i, SideData<'i>>,
    pub media: StreamMedia<'i>,
}

/// Which kind of stream it is.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = u4)]
pub enum StreamKind {
    Video,
    Sound,
    /// Timed metadata, subtitles.
    Other,
}

/// What a stream's packets decode to.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq), ww_repr = u4)]
pub enum StreamMedia<'i> {
    Video(VideoParams<'i>),
    Sound(SoundParams<'i>),
    Other,
}

/// A video stream's pictures.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct VideoParams<'i> {
    pub width: u32,
    pub height: u32,
    /// The pixel format by FFmpeg's name, `yuv420p`.
    pub format: Option<&'i str>,
    /// The pixels' aspect ratio; 0/1 where unknown.
    pub sample_aspect: Ratio32,
    pub frame_rate: Option<Ratio32>,
    /// Field order: 0 unknown, 1 progressive, then FFmpeg's interlaced orders.
    pub field_order: u32,
    /// Colour range: 0 unknown, 1 video range, 2 full range.
    pub color_range: u32,
    pub color_primaries: u32,
    pub color_trc: u32,
    pub color_space: u32,
    /// Chroma sample location, FFmpeg's number.
    pub chroma_location: u32,
    /// Frames a decoder holds before its first output.
    // spirit-level: allow(C0033) saved data, a count of frames: the wire shape of StreamParams keeps the field
    pub video_delay: u32,
}

/// A sound stream's samples.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct SoundParams<'i> {
    /// Samples a second.
    pub rate: u32,
    pub channels: u16,
    /// Which speakers the channels are, FFmpeg's native mask; 0 where the layout names none.
    pub layout_mask: u64,
    /// The sample format by FFmpeg's name, `fltp`.
    pub format: Option<&'i str>,
    /// Samples a channel in each packet, 0 where it varies.
    pub frame_size: u32,
    pub block_align: u32,
    /// Samples the encoder put before the sound.
    pub initial_padding: u32,
    /// Samples the encoder put after the sound.
    pub trailing_padding: u32,
    /// Samples to decode before a seek's target to get it right.
    pub seek_preroll: u32,
}

/// A ratio of two 32-bit integers, as FFmpeg gives time bases and aspect ratios.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash))]
pub struct Ratio32 {
    pub num: i32,
    pub den: i32,
}

/// Side data of a packet or a stream: FFmpeg's `AVPacketSideDataType` number of its kind, and its bytes.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct SideData<'i> {
    pub kind: u32,
    pub bytes: RefVec<'i, u8>,
}

/// What a packet holds, as the codec's parser and its headers tell.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = u4)]
pub enum FrameType {
    /// A picture a decode can start at and give every frame on from there.
    Idr,
    /// A picture coded alone that is not an IDR: a recovery point, or an I-picture inside a group.
    I,
    /// A picture predicted from earlier ones.
    P,
    /// A picture predicted from earlier and later ones.
    B,
    /// A picture whose type the parser does not tell.
    Picture,
    Sound,
    /// Neither a picture nor sound.
    Other,
}

/// A keyframe of a packet track: the item of its keys track, whose start is the keyframe's presentation tick (its
/// [Packet::frame], else its decode tick).
///
/// A seek finds the IDR picture at or before a tick here, and a frame id the group it lies in.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash))]
pub struct Key {
    /// The run whose packet track holds the keyframe.
    pub run: RunId,
    /// The keyframe's item number in the packet track.
    pub item: u64,
    pub frame_type: FrameType,
    /// The ordinal of the frame at the key's start in the track's frame index, where a read of the index may start at
    /// this keyframe: a replay of the index's placement from its packet places the same frames from its start on as a
    /// replay from the track's first packet. None where it may not, the keyframe has no frame, or its frame is late.
    #[default = None]
    #[since = "w1.2"]
    pub ordinal: Option<u64>,
}
