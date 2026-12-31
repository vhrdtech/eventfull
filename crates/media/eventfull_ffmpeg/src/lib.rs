//! FFmpeg for eventfull's media contracts: read by range, hardware decode, one read into encoders and files (native).
//!
//! The one eventfull crate that links FFmpeg, through `ffmpeg-next` against the system libraries. It implements
//! [`VideoRead`](eventfull_picture::VideoRead) and [`SoundRead`](eventfull_sound::SoundRead) over any file FFmpeg
//! opens; no `ffmpeg-next` type is part of its interface, so a consumer never matches its version.
//!
//! - [`VideoReader`]: the frames on screen during any span, every frame or one per slot of a rate. It seeks to the
//!   keyframe before the span, stepping back further where the container's index points past it, and decodes on:
//!   a read costs the span plus at most one group of pictures. Frames come in the decoder's own I420 or NV12, or
//!   scaled and converted through FFmpeg's filter graph with each frame's colour matrix and range. An instant span
//!   gives the frame on screen at a tick: the frame-exact seek. [`Frames::next_frame`] lends each frame without a
//!   copy; [`Frames::pictures`] copies each into a `Picture`, as `VideoRead` gives them.
//! - Hardware decode on VA-API or CUDA (NVDEC) where [`VideoOptions`] ask for it, else on a fallback, also where
//!   the device fails before its first frame ([`Fallback`]); a frame the GPU decodes is copied to memory, so frames
//!   are the same either way. [`devices`] says which decode on this PC. Of several graphics chips the one that takes the
//!   stream's codec, profile and size decodes ([`NodeChoice`]), and is remembered; [`DecodedBy`] names it.
//!   On the CPU the decoder runs the
//!   [`DecodeThreads`] the options give: one by default, or frame and slice threads up to one a core, the same frames.
//! - [`FrameSet`]: a reader gives every frame, or only the frames on a grid, the decoder skipping the frames no
//!   other refers to: a stream whose grid frames are its only reference frames reads at the grid's rate for the cost
//!   of decoding those alone.
//! - [`SoundReader`]: the sound of any span resampled to a rate and channel count, sample `k` at
//!   `start + k / rate`, with a pre-roll before the span and silence where the file has no sound.
//! - [`probe`]: a file's streams and length without decoding; [`runtime`]: the FFmpeg libraries in use.
//! - [`scan`] and [`FrameScan`]: the frame index of a variable-rate video by a packet scan, no frame decoded: each
//!   frame's start, keyframe flag and byte offset in presentation order, in a [`ScannedIndex`] that answers
//!   `FrameIndex` and grows while the file is still being written.
//! - [`Pump`]: one read of a file. Each packet goes to every [`PacketSink`], each frame decoded from it to every
//!   [`FrameSink`]: one decode writes many outputs. Sinks: [`Remux`] (streams copied, never re-encoded),
//!   [`VideoEncoder`] (an encoder by name with options, every frame or one per slot of a rate), [`ImageWriter`]
//!   (JPEG files), [`RawVideo`] (frames of a shape), [`RawSound`] (f32 or s16), [`SoundEncoder`] (FLAC, or any
//!   encoder by name), [`Mux`] (encoded video and sound in one file), [`SoundEdit`] (a closure changes the samples
//!   on the way). A slot `i` of a rate holds the frame on screen at `i / rate` from tick 0; sound is written from
//!   tick 0, silent where the file has none. [`Pump::run_ranges`] reads ranges of the file back to back on an
//!   output clock: frame-exact starts, sound cut to the sample. [`Pump::run_from`] reads a span from the IDR picture
//!   at or before its start to a [`SpanEnd`] that may move while it runs; each sink takes the span
//!   ([`FrameSink::span`]) and writes what falls in it, so spans joined anywhere write what one read writes.
//! - Caller sinks: the encoders and [`ImageWriter`] hand their packets to a [`PacketOut`], [`RawVideo`] its frames to
//!   a [`FrameOut`], [`RawSound`] its samples to a [`SampleOut`]; the file sinks are their default outs.
//! - [`Threaded`]: a frame sink on a thread of its own behind a bounded queue; frames are shared, not copied, so the
//!   pump decodes on while the sink converts and encodes.
//! - [`FilterGraph`]: FFmpeg's filters from a spec over frames, times kept; [`SoundGraph`] the same over sound;
//!   [`Filtered`] puts a sink behind them.
//! - [`PacketSource`]: packets a caller holds, such as a track of a tape, opened as [`MediaSource::Packets`] by the
//!   pump and both readers as a file is, with the same seeks, hardware decode and ticks. Each packet's bytes are a
//!   [`PacketBytes`] over any owner: FFmpeg reads them in place and drops the owner with its last reference, so no
//!   packet is copied on the way to the decoder. A change of a stream's parameters reopens its decoder; a source
//!   still being written is followed. [`MemoryPackets`] keeps a pump's packets in memory as such a source.
//! - [`PacketMux`]: a file written from streams' parameters and packets as they are, a stream copy: MP4, MPEG-TS or
//!   any container FFmpeg writes. Each [`PacketBytes`] goes to the muxer by reference; timestamps that go back are
//!   refused, naming the packet. [`PacketMux::copy`] writes a [`PacketSource`]'s span from the keyframe before it,
//!   following a source still being written to its end. [`Remux`] is one use of it.
//! - [`SkippedPacket`]: a packet its decoder refuses as invalid data does not end a read. The pump tells each frame
//!   sink ([`FrameSink::skipped`]), a reader its caller ([`VideoReader::on_skipped`], [`SoundReader::on_skipped`]). A
//!   read of a whole stream of which nothing decodes is still an error.
//! - Feature `synth`: a synthetic recording (grey scenes with cuts, stamped frame indices, a tone, a jump) for tests
//!   and benches.
//!
//! Ticks count the file's media clock: a nanosecond each, tick 0 the earliest start of its video and audio stream.
//! Both readers of a file count the same ticks. Mapping them to a run's clock is the caller's.
//!
//! Its items in `FEATURES.md`: `TL-102`, `TL-103`, `TL-105`, `TL-109`, `TL-111`, `TL-113`, `TL-120`, `TL-121`, `TL-123`, `TL-372`, `TL-386`.

mod error;
mod feed;
mod filter;
mod held;
#[expect(unsafe_code, reason = "ffmpeg-next has no safe interface for hardware devices")]
mod hw;
mod index;
mod memory;
mod nal;
mod nodes;
mod packet_source;
#[cfg(feature = "packets")]
mod packets;
#[expect(
    unsafe_code,
    reason = "ffmpeg-next reads few fields of a stream's codec parameters, and none of its extradata"
)]
mod params;
mod params_in;
#[expect(unsafe_code, reason = "ffmpeg-next has no interface to FFmpeg's codec parsers")]
mod parse;
mod pump;
#[expect(unsafe_code, reason = "ffmpeg-next has no safe interface for a new reference to a frame's buffers")]
mod share;
mod sinks;
mod skip;
mod sound;
mod source;
#[cfg(feature = "synth")]
pub mod synth;
mod video;

pub use crate::error::{FfmpegCause, FfmpegError, PacketsError};
pub use crate::feed::{MediaSource, SegmentFeed};
pub use crate::filter::{FilterGraph, SoundGraph};
pub use crate::held::{PACKET_BYTES_MAX, PACKET_PADDING, PacketBytes, PacketBytesError};
pub use crate::index::{FrameScan, REORDER_FRAMES_MAX, ScanCounts, ScanStep, ScannedIndex, scan};
pub use crate::memory::{MemoryPackets, MemorySource, MemoryWriter};
pub use crate::nodes::{DecodeWatch, DecodedBy, NodeChoice, RenderNode};
pub use crate::packet_source::{HeldPacket, Next, PacketSource, SourceError};
pub use crate::params::{MediaParams, Ratio, SoundParams, StreamParams, VideoParams};
pub use crate::pump::{
    DecodedSound, DecodedVideo, FrameSink, FrameType, PacketKind, PacketSink, Pump, PumpOptions, Pumped, SourcePacket, SpanEnd,
};
pub use crate::sinks::{
    Copied, CopyOptions, CopyStart, CopyStreams, EncodeSize, EncodedFile, EncodedPacket, EncodedStream, Filtered, FrameOut, ImageOptions,
    ImageWriter, JpegFiles, Mux, MuxOptions, PacketMux, PacketOut, Pick, RawFormat, RawFrame, RawSound, RawSoundFile, RawVideo,
    RawVideoFile, Remux, SampleOut, Setup, SoundEdit, SoundEncoder, SoundEncoderOptions, Threaded, VideoEncoder, VideoEncoderOptions,
    to_s16,
};
pub use crate::skip::{SkippedPacket, SkippedPackets};
pub use crate::sound::{SoundReader, SoundSpan};
pub use crate::source::{SourceInfo, probe};
pub use crate::video::{
    DecodeThreads, Fallback, Frame, FrameIter, FrameSet, Frames, PlaneRef, ThreadKind, VideoOptions, VideoReader, devices,
};

/// The FFmpeg libraries this build runs on, as a run record names them: `libavcodec 62.11.100`.
pub fn runtime() -> String {
    let v = ffmpeg_next::codec::version();
    format!("libavcodec {}.{}.{}", v >> 16, (v >> 8) & 0xff, v & 0xff)
}
