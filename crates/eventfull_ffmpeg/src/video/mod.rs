//! The video reader: a file's best video stream, its decoder on a GPU or the CPU, frames of any span.

pub(crate) mod frames;
pub(crate) mod probe;

use std::path::Path;

use eventfull_picture::{FrameRate, FrameShape, HwDecode, Step, TICKS_PER_SECOND, VideoFrame, VideoInfo, VideoRead};
use eventfull_time::{Tick, TickSpan};
use ffmpeg_next::format::Pixel;
use ffmpeg_next::{Dictionary, Rational, codec, decoder};

use crate::error::{FfmpegCause, FfmpegError, ff};
use crate::pump::PacketKind;
use crate::skip::{OnSkipped, Sent, SkippedPacket};
use crate::source::{Input, frame_rate};
use crate::{MediaSource, hw};

pub use self::frames::{Frame, FrameIter, Frames, PlaneRef};

/// Where a video reader decodes: on `device`, else on `fallback` where that device does not open, has no decoder
/// for the stream's codec, or fails as it starts ([`Fallback`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct VideoOptions {
    /// The device asked for.
    pub device: HwDecode,
    /// The device used where `device` does not decode the stream.
    pub fallback: HwDecode,
    /// The threads of FFmpeg's decoder on the CPU; a GPU's decoder takes none.
    pub threads: DecodeThreads,
}

impl VideoOptions {
    /// Decode on `device` only, on one thread where that is the CPU: no fallback.
    pub fn only(device: HwDecode) -> Self {
        Self { device, fallback: device, threads: DecodeThreads::default() }
    }

    /// These options with the decoder's threads on the CPU set to `threads`.
    pub fn with_threads(self, threads: DecodeThreads) -> Self {
        Self { threads, ..self }
    }
}

/// The threads of FFmpeg's video decoder on the CPU.
///
/// Frame threads decode several frames at once, each on its own thread, and give them out in order a few frames
/// late: the most speed, for a read of every frame. Slice threads split one frame across threads where the encoder
/// cut it into slices: no delay. The frames are the same either way. The default is one thread, no delay.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DecodeThreads {
    /// Threads; 0 takes one a core, as FFmpeg counts them.
    pub count: u16,
    /// Which kind.
    pub kind: ThreadKind,
}

impl DecodeThreads {
    /// One thread: the decode as it runs without threads.
    pub const ONE: Self = Self { count: 1, kind: ThreadKind::Both };

    /// `count` threads of both kinds: frame threads where the codec has them, else slice threads; 0 takes one a core.
    pub fn count(count: u16) -> Self {
        Self { count, kind: ThreadKind::Both }
    }
}

impl Default for DecodeThreads {
    fn default() -> Self {
        Self::ONE
    }
}

/// Which threads a decoder runs: frame threads, slice threads, or frame threads where the codec has them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ThreadKind {
    /// Several frames at once.
    Frame,
    /// The slices of one frame at once.
    Slice,
    /// Frame threads where the codec has them, else slice threads.
    #[default]
    Both,
}

impl DecodeThreads {
    /// The decoder's options that set these threads, as FFmpeg names them.
    fn dictionary(self) -> Dictionary<'static> {
        let mut options = Dictionary::new();
        let kind = match self.kind {
            ThreadKind::Frame => "frame",
            ThreadKind::Slice => "slice",
            ThreadKind::Both => "frame+slice",
        };
        options.set("threads", &self.count.to_string());
        options.set("thread_type", kind);
        options
    }
}

/// A device given up for the fallback: it failed as it started, a reader's before its first frame, a pump's within
/// its first packets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fallback {
    /// The device that failed.
    pub from: HwDecode,
    /// The device that decodes since.
    pub to: HwDecode,
    /// The step that failed: `decode the video`.
    pub step: &'static str,
    /// What FFmpeg said.
    pub cause: FfmpegCause,
}

/// Which frames a [`VideoReader`] gives: every frame of the stream, or only those on a grid.
///
/// A stream coded so that its frames on a grid are its only reference frames, the frames between them B-frames
/// that no frame refers to, reads at the grid's rate for the cost of decoding the grid's frames alone: a 12 fps
/// video with a reference frame every sixth frame reads as 2 fps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum FrameSet {
    /// Every frame.
    #[default]
    Every,
    /// Only the frames that start on a slot of `rate` from tick 0 ([`FrameRate::slot`]), each on screen until the
    /// next slot; the others are decoded where frames on the grid refer to them, and never given.
    Grid {
        /// The grid's rate.
        rate: FrameRate,
        /// The decoder skips the frames no other frame refers to, FFmpeg's `skip_frame` at `nonref`.
        references_only: bool,
    },
}

impl FrameSet {
    /// Where the frame that starts at `t` stays on screen until, when it is given: its own `end` for every frame;
    /// on a grid the next slot, and `None` for a frame off the grid.
    pub(crate) fn end_of(self, t: i64, end: i64) -> Option<i64> {
        let Self::Grid { rate, .. } = self else {
            return Some(end);
        };
        let (num, den) = (i128::from(rate.num.get()), i128::from(rate.den.get()));
        // the last slot at or before t, slots rounded down to a tick, then whether t is that slot exactly
        let i = u64::try_from(((i128::from(t) + 1) * num - 1) / (den * i128::from(TICKS_PER_SECOND))).ok()?;
        let slot = rate.slot(Tick(0), i)?;
        if slot.0 != t {
            return None;
        }
        rate.slot(Tick(0), i + 1).map(|next| next.0)
    }

    /// Whether the decoder skips the frames no other frame refers to.
    pub(crate) fn references_only(self) -> bool {
        matches!(self, Self::Grid { references_only: true, .. })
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
    pub(crate) sent: Sent,
    on_skipped: Option<OnSkipped>,
    pub(crate) device: Option<Device>,
    pub(crate) rate: Rational,
    info: VideoInfo,
    /// The stream's codec parameters, for the fallback's decoder.
    params: codec::Parameters,
    options: VideoOptions,
    /// The decoder has given a frame: from then on its errors are errors, not a reason to fall back.
    pub(crate) proven: bool,
    /// The fallback taken and not reported yet.
    fallback: Option<Fallback>,
    /// The generation of the stream's parameters the decoder opened on ([`Input::generation`]).
    pub(crate) generation: u32,
    /// The frames it gives.
    pub(crate) set: FrameSet,
}

impl VideoReader {
    /// Open the video of the file at `path`, decoded where `options` say.
    pub fn open(path: &Path, options: VideoOptions) -> Result<Self, FfmpegError> {
        Self::open_source(MediaSource::File(path.to_owned()), options)
    }

    /// Open the video of `source`, decoded where `options` say: a file, or a caller's packets read where they lie.
    ///
    /// A byte stream cannot seek, so a reader over one reads only its first span. A packet source that is still
    /// being written reads as far as it holds packets now, as a file being written does; where its stream's
    /// parameters change, the decoder gives what it holds and opens again on the new ones.
    pub fn open_source(source: MediaSource, options: VideoOptions) -> Result<Self, FfmpegError> {
        let input = Input::open_source(source)?;
        let no_video = || FfmpegError::NoVideo { input: input.name.clone() };
        let index = input.video.ok_or_else(no_video)?;
        let params = input.parameters(index).ok_or_else(no_video)?;
        let (tb, rate) = (input.time_base(index), input.frame_rate(index));
        let (decoder, device, decode) = open_video(&params, options)?;
        let info = VideoInfo {
            width: decoder.width(),
            height: decoder.height(),
            frame_rate: frame_rate(rate),
            length: input.length(),
            decode,
        };
        let generation = input.generation(index);
        let sent = Sent::new(index, PacketKind::Video, &decoder);
        Ok(Self {
            input,
            index,
            tb,
            decoder,
            sent,
            on_skipped: None,
            device,
            rate,
            info,
            params,
            options,
            proven: false,
            fallback: None,
            generation,
            set: FrameSet::Every,
        })
    }

    /// Open the decoder again on the stream's parameters as they are now, on the device it decodes on; the old one
    /// gave every frame it held.
    pub(crate) fn reopen(&mut self) -> Result<(), FfmpegError> {
        let params = self
            .input
            .parameters(self.index)
            .ok_or_else(|| FfmpegError::NoVideo { input: self.input.name.clone() })?;
        let options = if self.info.decode == self.options.device {
            self.options
        } else {
            VideoOptions::only(self.info.decode).with_threads(self.options.threads)
        };
        let (decoder, device, decode) = open_video(&params, options)?;
        (self.decoder, self.device, self.params) = (decoder, device, params);
        self.sent.restart(&self.decoder);
        (self.tb, self.rate) = (self.input.time_base(self.index), self.input.frame_rate(self.index));
        self.info.width = self.decoder.width();
        self.info.height = self.decoder.height();
        self.info.frame_rate = frame_rate(self.rate);
        self.info.decode = decode;
        self.generation = self.input.generation(self.index);
        Ok(())
    }

    /// Tell `told` of each packet the decoder refuses as invalid data from now on; the read goes on past it.
    ///
    /// Without it such a packet is skipped unsaid. Each read decodes from before its span, and may step back further to
    /// find its start: a packet decoded again is told again. A read from the file's start to its end of which nothing
    /// decodes is an error.
    pub fn on_skipped(&mut self, told: impl FnMut(&SkippedPacket) + Send + 'static) {
        self.on_skipped = Some(Box::new(told));
    }

    /// Tell the caller of a packet skipped.
    pub(crate) fn skipped(&mut self, packet: &SkippedPacket) {
        if let Some(told) = self.on_skipped.as_mut() {
            told(packet);
        }
    }

    /// The video stream.
    pub fn info(&self) -> &VideoInfo {
        &self.info
    }

    /// The frames it gives from now on: every frame, as it opens, or only those on a grid.
    pub fn set_frames(&mut self, set: FrameSet) {
        self.set = set;
    }

    /// The frames it gives.
    pub fn frame_set(&self) -> FrameSet {
        self.set
    }

    /// The stream's codec as FFmpeg names it: `h264`, `hevc`, `av1`.
    pub fn codec(&self) -> &'static str {
        self.params.id().name()
    }

    /// The fallback taken, once: `Some` the first time it is asked after the device failed, then `None`.
    ///
    /// A device that fails before it gives its first frame is given up for the fallback and the read starts again
    /// there; [`info`](Self::info) names the fallback from then on.
    pub fn take_fallback(&mut self) -> Option<Fallback> {
        self.fallback.take()
    }

    /// Whether an error now gives the device up for the fallback: it has given no frame yet, and there is another.
    pub(crate) fn may_fall_back(&self) -> bool {
        let from = self.info.decode;
        !self.proven && from != HwDecode::Software && from != self.options.fallback
    }

    /// Give up the device for the fallback after `error`, where the device has given no frame yet: whether it did.
    pub(crate) fn fall_back(&mut self, error: &FfmpegError) -> Result<bool, FfmpegError> {
        let FfmpegError::Ffmpeg { step, source } = *error else {
            return Ok(false);
        };
        if !self.may_fall_back() {
            return Ok(false);
        }
        let (from, to) = (self.info.decode, self.options.fallback);
        let (decoder, device, decode) = open_video(&self.params, VideoOptions::only(to).with_threads(self.options.threads))?;
        (self.decoder, self.device, self.info.decode) = (decoder, device, decode);
        self.sent.restart(&self.decoder);
        self.fallback = Some(Fallback { from, to: decode, step, cause: source });
        Ok(true)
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

    fn keyframe_at(&mut self, t: Tick, shape: FrameShape) -> Result<Option<VideoFrame>, FfmpegError> {
        Frames::keyframe(self, t, shape)?.pictures().next().transpose()
    }

    fn frames_at(&mut self, ticks: &[Tick], shape: FrameShape) -> Result<Vec<Option<VideoFrame>>, FfmpegError> {
        let Some(first) = ticks.first() else {
            return Ok(Vec::new());
        };
        let mut frames = Frames::new(self, TickSpan::instant(*first), shape, Step::Every)?.pictures();
        ticks.iter().map(|t| frames.on_to(*t)).collect()
    }
}

/// The GPU decoders that decode on this PC, and the CPU, which always does.
///
/// A device counts where it opens and decodes a short generated H.264 clip from its second keyframe, as a seek
/// does, to the CPU's pictures; without libx264 in this FFmpeg build no clip is made and no GPU counts. FFmpeg's
/// log is silent while it probes: a device that fails is the answer, not an error.
pub fn devices() -> Vec<HwDecode> {
    if crate::source::init().is_err() {
        return vec![HwDecode::Software];
    }
    ffmpeg_next::log::set_level(ffmpeg_next::log::Level::Quiet);
    let found = [HwDecode::Software, HwDecode::Vaapi, HwDecode::Cuda, HwDecode::D3d11va]
        .into_iter()
        .filter(|d| probe::decodes(*d))
        .collect();
    ffmpeg_next::log::set_level(ffmpeg_next::log::Level::Error);
    found
}

/// The video decoder of a stream of `params` on the device `options` name, else on its fallback, and where it decodes.
///
/// On the CPU the decoder runs the threads `options` give; on a GPU one thread feeds the device.
pub(crate) fn open_video(
    params: &codec::Parameters,
    options: VideoOptions,
) -> Result<(decoder::Video, Option<Device>, HwDecode), FfmpegError> {
    let codec = decoder::find(params.id());
    for decode in [options.device, options.fallback] {
        let mut context = codec::context::Context::from_parameters(params.clone()).map_err(ff("open the video decoder"))?;
        let device = match (decode, codec) {
            (HwDecode::Software, _) => None,
            (_, Some(codec)) => match hw::attach(decode, &codec, &mut context) {
                Some(pixel) => Some(Device { pixel }),
                None => continue,
            },
            (_, None) => continue,
        };
        let threads = if device.is_some() { DecodeThreads::ONE } else { options.threads };
        let codec = codec.ok_or(ffmpeg_next::Error::DecoderNotFound).map_err(ff("open the video decoder"))?;
        let decoder = context
            .decoder()
            .open_as_with(codec, threads.dictionary())
            .and_then(|opened| opened.video())
            .map_err(ff("open the video decoder"))?;
        return Ok((decoder, device, decode));
    }
    Err(FfmpegError::NoDevice { fallback: options.fallback })
}
