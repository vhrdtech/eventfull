//! Reading a video: its stream's info, the shape and step of the frames asked, and the [VideoRead] trait.

use alloc::sync::Arc;
use alloc::vec::Vec;
use core::num::NonZeroU32;

use eventfull_time::{Tick, TickSpan, Ticks};

use crate::{Picture, PixelFormat, TICKS_PER_SECOND};

/// Where a video is decoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum HwDecode {
    /// On the CPU.
    #[default]
    Software,
    /// On the GPU through VA-API (Linux: Intel, AMD).
    Vaapi,
    /// On an NVIDIA GPU through CUDA (NVDEC).
    Cuda,
    /// On the GPU through Direct3D 11 (Windows).
    D3d11va,
}

/// Frames per second as a fraction: 60000/1001 for NTSC's 59.94.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FrameRate {
    /// Frames in `den` seconds.
    pub num: NonZeroU32,
    /// Seconds of `num` frames.
    pub den: NonZeroU32,
}

impl FrameRate {
    /// Slot `i` of a grid of this rate from `start`, on a media clock: rounded down to a whole tick; `None` past
    /// the clock's ticks.
    pub fn slot(self, start: Tick, i: u64) -> Option<Tick> {
        let off = i128::from(i) * i128::from(self.den.get()) * i128::from(TICKS_PER_SECOND) / i128::from(self.num.get());
        i64::try_from(i128::from(start.0) + off).ok().map(Tick)
    }
}

/// A video stream as a reader sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VideoInfo {
    /// Width, pixels.
    pub width: u32,
    /// Height, pixels.
    pub height: u32,
    /// Frames per second as the source gives them; `None` where it does not, or where the rate varies.
    pub frame_rate: Option<FrameRate>,
    /// How long the stream is on its media clock; `None` where the source does not say.
    pub length: Option<Ticks>,
    /// Where its frames are decoded.
    pub decode: HwDecode,
}

/// What the frames come as.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FrameShape {
    /// At the source's size, in the decoder's own planes: I420 or NV12 for video, other formats converted to I420.
    Planes,
    /// Scaled to a size and converted to a pixel format.
    Scaled {
        /// Width, pixels.
        width: NonZeroU32,
        /// Height, pixels.
        height: NonZeroU32,
        /// The pixel format.
        format: PixelFormat,
    },
}

/// Which frames of a span are read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Step {
    /// Every frame on screen during the span: the one at its start, then each that starts inside it.
    Every,
    /// The frame on screen at each slot of a grid from the span's start ([FrameRate::slot]): one frame repeats
    /// where the rate is above the source's, and frames are skipped where it is below.
    Rate(FrameRate),
}

/// A frame read from a video.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VideoFrame {
    /// Where the frame starts on the media clock: its presentation time.
    pub start: Tick,
    /// The tick it is read for: the slot of a rate, else its start or the span's start, whichever is later.
    pub at: Tick,
    /// Whether it is a keyframe: seeking decodes from one.
    pub keyframe: bool,
    /// Its picture; the same `Arc` for the same picture, so the GPU uploads it once.
    pub picture: Arc<Picture>,
}

/// A video read by span: a file through a decoder, a folder of stills, a camera's recording.
///
/// Ticks count the source's media clock: a tick is a nanosecond ([TICKS_PER_SECOND]), tick 0 the earliest start of
/// the source's streams. Mapping them to a run's clock is the caller's. Each call to [VideoRead::frames] may seek;
/// reading on from there does not. A player reads the picture and the sound through a reader each.
pub trait VideoRead {
    /// Why a read failed.
    type Error: core::error::Error + Send + Sync + 'static;
    /// The frames of a span, in presentation order.
    type Frames<'r>: Iterator<Item = Result<VideoFrame, Self::Error>>
    where
        Self: 'r;

    /// The stream read.
    fn info(&self) -> &VideoInfo;

    /// The frames on screen during `span`, in `shape`, every frame or at a rate as `step` says. An instant span
    /// gives the one frame on screen at that tick.
    ///
    /// # Errors
    ///
    /// The source could not seek or decode, or refuses `shape`.
    fn frames(&mut self, span: TickSpan, shape: FrameShape, step: Step) -> Result<Self::Frames<'_>, Self::Error>;

    /// The frame on screen at `t`: the frame-exact seek. `None` before the first frame or past the last.
    ///
    /// # Errors
    ///
    /// As [VideoRead::frames].
    fn frame_at(&mut self, t: Tick, shape: FrameShape) -> Result<Option<VideoFrame>, Self::Error> {
        self.frames(TickSpan::instant(t), shape, Step::Every)?.next().transpose()
    }

    /// The keyframe on screen at `t`, decoded alone. [VideoRead::frame_at] reads on past a frame to learn where it
    /// ends, and a decoder that reorders frames gives one only after the frames it holds back; a reader that can
    /// stops at the keyframe instead. At a tick that is not on a keyframe, a reader may give the keyframe before it.
    ///
    /// # Errors
    ///
    /// As [VideoRead::frames].
    fn keyframe_at(&mut self, t: Tick, shape: FrameShape) -> Result<Option<VideoFrame>, Self::Error> {
        self.frame_at(t, shape)
    }

    /// The frame on screen at each of `ticks`, in ascending order, each as [VideoRead::frame_at] gives it. A reader
    /// that can seeks once and decodes on from one to the next, converting only the frames asked for: for ticks
    /// between two keyframes, that decodes the frames between them once.
    ///
    /// # Errors
    ///
    /// As [VideoRead::frames].
    fn frames_at(&mut self, ticks: &[Tick], shape: FrameShape) -> Result<Vec<Option<VideoFrame>>, Self::Error> {
        ticks.iter().map(|t| self.frame_at(*t, shape)).collect()
    }
}
