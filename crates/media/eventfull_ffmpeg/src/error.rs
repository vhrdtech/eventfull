//! What can go wrong in a read.

use std::path::PathBuf;

use eventfull_picture::{HwDecode, PictureError};

/// What FFmpeg answered when it refused a step: its error code and message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FfmpegCause(pub(crate) ffmpeg_next::Error);

impl FfmpegCause {
    /// FFmpeg's error code, `AVERROR(...)`: negative.
    pub fn code(&self) -> i32 {
        i32::from(self.0)
    }
}

impl core::fmt::Display for FfmpegCause {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        self.0.fmt(f)
    }
}

impl core::error::Error for FfmpegCause {}

/// Why a read failed.
#[derive(Debug)]
pub enum FfmpegError {
    /// FFmpeg refused a step.
    Ffmpeg {
        /// The step: `open the file`, `decode the video`.
        step: &'static str,
        /// What FFmpeg said.
        source: FfmpegCause,
    },
    /// The input has no video stream.
    NoVideo {
        /// The input: a file's path, or a packet source's name.
        input: String,
    },
    /// The input has no audio stream.
    NoAudio {
        /// The input: a file's path, or a packet source's name.
        input: String,
    },
    /// Neither the device asked for nor its fallback decodes the video.
    NoDevice {
        /// The fallback that could not decode it.
        fallback: HwDecode,
    },
    /// This FFmpeg build lacks an encoder.
    NoEncoder {
        /// The encoder: `libx264`.
        name: String,
    },
    /// A sink's option is out of its range: a zero size, a JPEG quality past 31.
    BadOption {
        /// The option: `quality`.
        what: &'static str,
    },
    /// A sink could not write its file.
    Io {
        /// The file.
        path: PathBuf,
        /// What the system said.
        source: std::io::Error,
    },
    /// The pump stopped: its cancel flag was set.
    Cancelled,
    /// A sink's thread could not start.
    Thread {
        /// What the system said.
        source: std::io::Error,
    },
    /// A sink on its own thread stopped before the pump finished it, without an error of its own.
    SinkStopped,
    /// A tick is past what the file's clock can seek to, or a read from it finds no start within its bounds.
    Range {
        /// The tick, ns of the media clock.
        at: i64,
    },
    /// A mux waited too long for its first video frame: its sound reached this tick, ns of the media clock.
    VideoLate {
        /// The start of the sound that went past the wait.
        at: i64,
    },
    /// A decoded frame does not make a picture: a side past the largest a picture holds.
    Picture(PictureError),
    /// A packet source failed, or gave what no decoder takes.
    Packets(PacketsError),
    /// A caller's sink or out failed: its own error, kept as the cause.
    Sink(crate::SourceError),
}

/// Why a read of a [`PacketSource`](crate::PacketSource) failed, or a [`PacketMux`](crate::PacketMux) refused a
/// packet.
#[derive(Debug)]
pub enum PacketsError {
    /// The source failed.
    Source(crate::SourceError),
    /// A packet or a parameter change names a stream the source has not given parameters for, or an index past
    /// any container's.
    UnknownStream {
        /// The stream's index.
        stream: usize,
    },
    /// This FFmpeg build knows no codec of a stream's name.
    UnknownCodec {
        /// The codec's name.
        name: String,
    },
    /// A packet's timestamps go back: its dts is not after the last one of its stream, or its pts is before its dts.
    Timestamps {
        /// Its stream.
        stream: usize,
        /// Its number among the packets given to the file, from 0.
        packet: u64,
        /// Its presentation timestamp in its stream's time base.
        pts: Option<i64>,
        /// Its decode timestamp in its stream's time base.
        dts: Option<i64>,
        /// The decode timestamp of its stream's packet before it, where there was one.
        previous: Option<i64>,
    },
    /// A stream's parameters changed in a way the file cannot hold: another codec, or another setup in a container
    /// that keeps one in its header (MP4).
    Changed {
        /// The stream.
        stream: usize,
        /// The number of the first packet the new parameters apply to.
        packet: u64,
    },
    /// A stream appeared after the file's header was written.
    NewStream {
        /// The stream's index.
        stream: usize,
    },
}

impl core::fmt::Display for PacketsError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Source(e) => write!(f, "the packet source failed: {e}"),
            Self::UnknownStream { stream } => write!(f, "a packet of stream {stream}, which has no parameters"),
            Self::UnknownCodec { name } => write!(f, "this FFmpeg build knows no codec `{name}`"),
            Self::Timestamps { stream, packet, pts, dts, previous } => match (pts, dts, previous) {
                (Some(pts), Some(dts), _) if pts < dts => {
                    write!(f, "packet {packet} of stream {stream}: its pts {pts} is before its dts {dts}")
                }
                (_, Some(dts), Some(previous)) => {
                    write!(f, "packet {packet} of stream {stream} goes back: dts {dts} after dts {previous}")
                }
                _ => write!(f, "packet {packet} of stream {stream}: its timestamps go back"),
            },
            Self::Changed { stream, packet } => write!(
                f,
                "stream {stream} changes its parameters before packet {packet}, which this container cannot hold (MPEG-TS can)"
            ),
            Self::NewStream { stream } => write!(f, "stream {stream} appeared after the file's header was written"),
        }
    }
}

impl core::error::Error for PacketsError {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        match self {
            Self::Source(e) => Some(&**e),
            Self::UnknownStream { .. }
            | Self::UnknownCodec { .. }
            | Self::Timestamps { .. }
            | Self::Changed { .. }
            | Self::NewStream { .. } => None,
        }
    }
}

impl From<PacketsError> for FfmpegError {
    fn from(e: PacketsError) -> Self {
        Self::Packets(e)
    }
}

impl core::fmt::Display for FfmpegError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Ffmpeg { step, source } => write!(f, "FFmpeg could not {step}: {source}"),
            Self::NoVideo { input } => write!(f, "{input}: no video stream"),
            Self::NoAudio { input } => write!(f, "{input}: no audio stream"),
            Self::NoDevice { fallback } => write!(f, "no device decodes this video, nor the fallback {fallback:?}"),
            Self::NoEncoder { name } => write!(f, "this FFmpeg build has no `{name}` encoder"),
            Self::BadOption { what } => write!(f, "the option `{what}` is out of its range"),
            Self::Io { path, source } => write!(f, "{}: {source}", path.display()),
            Self::Cancelled => write!(f, "cancelled"),
            Self::Thread { source } => write!(f, "a sink's thread could not start: {source}"),
            Self::SinkStopped => write!(f, "a sink's thread stopped before the end"),
            Self::Range { at } => write!(f, "tick {at} is out of the file's range"),
            Self::VideoLate { at } => write!(f, "the sound reached tick {at} before the first video frame"),
            Self::Picture(e) => write!(f, "a decoded frame: {e}"),
            Self::Packets(e) => write!(f, "{e}"),
            Self::Sink(e) => write!(f, "a sink failed: {e}"),
        }
    }
}

impl core::error::Error for FfmpegError {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        match self {
            Self::Ffmpeg { source, .. } => Some(source),
            Self::Picture(e) => Some(e),
            Self::Packets(e) => Some(e),
            Self::Sink(e) => Some(&**e),
            Self::Io { source, .. } | Self::Thread { source } => Some(source),
            Self::BadOption { .. }
            | Self::Cancelled
            | Self::SinkStopped
            | Self::NoVideo { .. }
            | Self::NoAudio { .. }
            | Self::NoDevice { .. }
            | Self::NoEncoder { .. }
            | Self::Range { .. }
            | Self::VideoLate { .. } => None,
        }
    }
}

impl From<PictureError> for FfmpegError {
    fn from(e: PictureError) -> Self {
        Self::Picture(e)
    }
}

/// A closure that wraps an FFmpeg error of `step`.
pub(crate) fn ff(step: &'static str) -> impl FnOnce(ffmpeg_next::Error) -> FfmpegError {
    move |source| FfmpegError::Ffmpeg { step, source: FfmpegCause(source) }
}

/// A closure that wraps an I/O error on `path`.
pub(crate) fn io(path: &std::path::Path) -> impl FnOnce(std::io::Error) -> FfmpegError + '_ {
    move |source| FfmpegError::Io { path: path.to_owned(), source }
}

/// The error of a stream that a device opened for it does not take: FFmpeg gives its CPU's frames instead, no error.
pub(crate) fn device_refuses() -> FfmpegError {
    ff("decode the video on the device")(ffmpeg_next::Error::Other { errno: ffmpeg_next::error::ENOTSUP })
}
