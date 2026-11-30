//! The video reader: a file's best video stream, its decoder on a GPU or the CPU, frames of any span.

pub(crate) mod frames;

use std::path::{Path, PathBuf};

use eventfull_picture::{FrameShape, HwDecode, Step, VideoInfo, VideoRead};
use eventfull_time::TickSpan;
use ffmpeg_next::format::Pixel;
use ffmpeg_next::{Rational, codec, decoder};

use crate::error::{FfmpegError, ff};
use crate::hw;
use crate::source::{Input, frame_rate};

pub use self::frames::{Frame, FrameIter, Frames, PlaneRef};

/// Where a video reader decodes: on `device`, else on `fallback` where that device does not open or has no decoder
/// for the stream's codec.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct VideoOptions {
    /// The device asked for.
    pub device: HwDecode,
    /// The device used where `device` does not decode the stream.
    pub fallback: HwDecode,
}

impl VideoOptions {
    /// Decode on `device` only: no fallback.
    pub fn only(device: HwDecode) -> Self {
        Self { device, fallback: device }
    }
}

/// The GPU the video decoder runs on.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Device {
    /// The pixel format of the frames it decodes, in its own memory.
    pub(crate) pixel: Pixel,
}

/// A file's video, open for reading frames of any span on its media clock.
///
/// Tick 0 is the earliest start of the file's video and audio stream, a tick a nanosecond: a
/// [`SoundReader`](crate::SoundReader) of the same file counts the same ticks. Each call to [`frames`](Self::frames) seeks to the
/// keyframe before the span and decodes on from there, so a read costs the span plus at most one group of pictures.
pub struct VideoReader {
    pub(crate) input: Input,
    pub(crate) index: usize,
    pub(crate) tb: Rational,
    pub(crate) decoder: decoder::Video,
    pub(crate) device: Option<Device>,
    pub(crate) rate: Rational,
    info: VideoInfo,
}

impl VideoReader {
    /// Open the video of the file at `path`, decoded where `options` say.
    pub fn open(path: &Path, options: VideoOptions) -> Result<Self, FfmpegError> {
        let input = Input::open(path)?;
        let index = input.video.ok_or_else(|| FfmpegError::NoVideo { path: PathBuf::from(path) })?;
        let stream = input.input.stream(index).ok_or_else(|| FfmpegError::NoVideo { path: PathBuf::from(path) })?;
        let (tb, rate) = (stream.time_base(), stream.avg_frame_rate());
        let (decoder, device, decode) = open_video(&stream, options)?;
        let info = VideoInfo {
            width: decoder.width(),
            height: decoder.height(),
            frame_rate: frame_rate(rate),
            length: input.length(),
            decode,
        };
        Ok(Self { input, index, tb, decoder, device, rate, info })
    }

    /// The video stream.
    pub fn info(&self) -> &VideoInfo {
        &self.info
    }

    /// The frames on screen during `span`, in `shape`, every frame or at a rate as `step` says, each borrowed until
    /// the next ([`Frames::next_frame`]) or as pictures ([`Frames::pictures`]).
    ///
    /// An instant span gives the one frame on screen at that tick: that is the frame-exact seek.
    pub fn frames(&mut self, span: TickSpan, shape: FrameShape, step: Step) -> Result<Frames<'_>, FfmpegError> {
        Frames::new(self, span, shape, step)
    }
}

impl VideoRead for VideoReader {
    type Error = FfmpegError;
    type Frames<'r> = FrameIter<'r>;

    fn info(&self) -> &VideoInfo {
        &self.info
    }

    fn frames(&mut self, span: TickSpan, shape: FrameShape, step: Step) -> Result<FrameIter<'_>, FfmpegError> {
        Ok(Frames::new(self, span, shape, step)?.pictures())
    }
}

/// The GPU decoders whose device opens on this PC, and the CPU, which always does.
///
/// FFmpeg's log is silent while it probes: a missing device is the answer, not an error.
pub fn devices() -> Vec<HwDecode> {
    if crate::source::init().is_err() {
        return vec![HwDecode::Software];
    }
    ffmpeg_next::log::set_level(ffmpeg_next::log::Level::Quiet);
    let found = [HwDecode::Software, HwDecode::Vaapi, HwDecode::Cuda, HwDecode::D3d11va]
        .into_iter()
        .filter(|d| hw::opens(*d))
        .collect();
    ffmpeg_next::log::set_level(ffmpeg_next::log::Level::Error);
    found
}

/// The video decoder of `stream` on the device `options` name, else on its fallback, and where it decodes.
pub(crate) fn open_video(
    stream: &ffmpeg_next::format::stream::Stream<'_>,
    options: VideoOptions,
) -> Result<(decoder::Video, Option<Device>, HwDecode), FfmpegError> {
    let codec = decoder::find(stream.parameters().id());
    for decode in [options.device, options.fallback] {
        let mut context = codec::context::Context::from_parameters(stream.parameters()).map_err(ff("open the video decoder"))?;
        let device = match (decode, codec) {
            (HwDecode::Software, _) => None,
            (_, Some(codec)) => match hw::attach(decode, &codec, &mut context) {
                Some(pixel) => Some(Device { pixel }),
                None => continue,
            },
            (_, None) => continue,
        };
        let decoder = context.decoder().video().map_err(ff("open the video decoder"))?;
        return Ok((decoder, device, decode));
    }
    Err(FfmpegError::NoDevice { fallback: options.fallback })
}
