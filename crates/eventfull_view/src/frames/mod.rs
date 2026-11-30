//! Video frames from the host (TL-38): the [FrameSource] seam, a frame's [Picture] as YUV planes, the
//! [PictureLane] of frames at zoom and the [FrameView] at the cursor.
//!
//! eventfull decodes nothing. The host indexes its video (one [FrameRef] per frame: ordinal, presentation span,
//! keyframe flag) and hands decoded pictures when asked, at full size for the frame view and at a lane's height for
//! the picture lane. A picture not decoded yet answers `None`; the host decodes it on its own thread and asks egui
//! for a repaint, and the next frame finds it. The index is the shape of the frame index track TL-38 stores later
//! (an event track on the stream's clock), so a store-backed source answers the same calls.
//!
//! The frames' ticks count the view's reference clock: a single asset's media clock is the run's clock. A source on
//! another clock is refused until clock maps compose (TL-38's rest).

mod lane;
mod view;

use std::sync::Arc;

use eventfull_time::{ClockKey, Rounding, SeriesTiming, Tick, TickSpan};
use exact_units::Index;

pub use lane::{PictureLane, PictureLaneInput, PictureTile, TILE_ALONG_MIN, TILES_MAX};
pub use view::{FrameView, Shown};

/// The largest side of a picture, in pixels: wgpu's default limit for a 2D texture.
pub const PICTURE_SIDE_MAX: u32 = 8192;

/// How a picture's pixels lie in its planes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PixelFormat {
    /// Three planes, Y then U then V, the chroma planes half the width and half the height, rounded up (4:2:0).
    I420,
    /// Two planes, Y then U and V interleaved, the chroma plane half the width and half the height, rounded up (4:2:0):
    /// what hardware decoders hand out.
    Nv12,
}

impl PixelFormat {
    /// Planes of a picture.
    pub fn planes(self) -> usize {
        match self {
            Self::I420 => 3,
            Self::Nv12 => 2,
        }
    }

    /// Bytes a texel of plane `plane` takes.
    pub fn texel_bytes(self, plane: usize) -> u32 {
        match (self, plane) {
            (Self::Nv12, 1) => 2,
            _ => 1,
        }
    }
}

/// Which YUV to RGB matrix a picture was encoded with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Matrix {
    /// ITU-R BT.601: standard definition.
    Bt601,
    /// ITU-R BT.709: high definition, the usual one.
    #[default]
    Bt709,
}

/// Which values a picture's samples span.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Range {
    /// Y from 16 to 235, U and V from 16 to 240: what video carries.
    #[default]
    Limited,
    /// Every sample from 0 to 255: JPEG and some cameras.
    Full,
}

/// How a picture's YUV samples turn into RGB.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct YuvColour {
    /// The matrix.
    pub matrix: Matrix,
    /// The range.
    pub range: Range,
}

/// One plane of a picture: rows of samples `stride` bytes apart.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plane {
    /// The plane's bytes, row after row.
    pub data: Vec<u8>,
    /// Bytes from one row's start to the next's.
    pub stride: u32,
}

/// Why a picture was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PictureError {
    /// A side is 0 or past [PICTURE_SIDE_MAX].
    Size {
        /// Width, pixels.
        width: u32,
        /// Height, pixels.
        height: u32,
    },
    /// Not as many planes as the format has.
    Planes {
        /// Planes the format has.
        want: usize,
        /// Planes given.
        got: usize,
    },
    /// A plane's stride is shorter than a row.
    Stride {
        /// Which plane.
        plane: usize,
        /// Its stride, bytes.
        stride: u32,
        /// A row's bytes.
        row_bytes: u32,
    },
    /// A plane holds fewer bytes than its rows need.
    Short {
        /// Which plane.
        plane: usize,
        /// Its bytes.
        len: usize,
        /// Bytes its rows need.
        need: u64,
    },
}

impl core::fmt::Display for PictureError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Size { width, height } => write!(f, "a picture of {width}x{height}: each side from 1 to {PICTURE_SIDE_MAX}"),
            Self::Planes { want, got } => write!(f, "{got} planes where the format has {want}"),
            Self::Stride { plane, stride, row_bytes } => write!(f, "plane {plane}: stride {stride} under a row's {row_bytes} bytes"),
            Self::Short { plane, len, need } => write!(f, "plane {plane}: {len} bytes where its rows need {need}"),
        }
    }
}

impl std::error::Error for PictureError {}

/// A decoded frame as YUV planes, checked: every plane holds its rows.
///
/// Hand the same `Arc` for the same picture: the GPU keeps a picture's textures by it and uploads a new `Arc` again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picture {
    width: u32,
    height: u32,
    format: PixelFormat,
    colour: YuvColour,
    planes: Vec<Plane>,
}

impl Picture {
    /// A picture of `width` by `height` pixels in `format`, its `planes` in the format's order.
    ///
    /// # Errors
    ///
    /// A side out of range, the wrong number of planes, or a plane whose stride or bytes do not hold its rows.
    pub fn new(width: u32, height: u32, format: PixelFormat, colour: YuvColour, planes: Vec<Plane>) -> Result<Self, PictureError> {
        if !(1..=PICTURE_SIDE_MAX).contains(&width) || !(1..=PICTURE_SIDE_MAX).contains(&height) {
            return Err(PictureError::Size { width, height });
        }
        if planes.len() != format.planes() {
            return Err(PictureError::Planes { want: format.planes(), got: planes.len() });
        }
        let p = Self { width, height, format, colour, planes };
        for (i, plane) in p.planes.iter().enumerate() {
            let [w, h] = p.plane_size(i);
            let row_bytes = w * format.texel_bytes(i);
            if plane.stride < row_bytes {
                return Err(PictureError::Stride { plane: i, stride: plane.stride, row_bytes });
            }
            let need = u64::from(plane.stride) * u64::from(h - 1) + u64::from(row_bytes);
            if (plane.data.len() as u64) < need {
                return Err(PictureError::Short { plane: i, len: plane.data.len(), need });
            }
        }
        Ok(p)
    }

    /// Width, pixels.
    pub fn width(&self) -> u32 {
        self.width
    }

    /// Height, pixels.
    pub fn height(&self) -> u32 {
        self.height
    }

    /// How its pixels lie in its planes.
    pub fn format(&self) -> PixelFormat {
        self.format
    }

    /// How its samples turn into RGB.
    pub fn colour(&self) -> YuvColour {
        self.colour
    }

    /// Its planes, in the format's order.
    pub fn planes(&self) -> &[Plane] {
        &self.planes
    }

    /// Texels across and down of plane `plane`: the picture's size for luma, half of it rounded up for chroma.
    pub fn plane_size(&self, plane: usize) -> [u32; 2] {
        if plane == 0 {
            [self.width, self.height]
        } else {
            [self.width.div_ceil(2), self.height.div_ceil(2)]
        }
    }
}

/// One frame of a source's index.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FrameRef {
    /// Its place in the source, from 0.
    pub ordinal: u64,
    /// Its presentation span on the source's clock: from its time to the next frame's.
    pub span: TickSpan,
    /// Whether it is a keyframe: seeking decodes from one.
    pub keyframe: bool,
}

/// How large a picture is asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PictureSize {
    /// The frame's own size: the frame view.
    Full,
    /// About this many pixels high, the width by the frame's aspect: a picture lane's tiles.
    Thumb {
        /// Pixels high.
        height_px: u32,
    },
}

/// A video as the host has it: its frame index and its pictures (TL-38). The host implements it; eventfull decodes
/// nothing.
///
/// Frames are in presentation order, their spans not overlapping, ticks on [FrameSource::clock].
pub trait FrameSource: Send + Sync {
    /// The clock the frames' ticks count.
    fn clock(&self) -> ClockKey;
    /// Frames indexed; it may grow while a video is still being read.
    fn len(&self) -> u64;
    /// Whether no frame is indexed yet.
    fn is_empty(&self) -> bool {
        self.len() == 0
    }
    /// Frame `ordinal`; none past the index.
    fn frame(&self, ordinal: u64) -> Option<FrameRef>;
    /// The last frame starting at or before `t`; none before the first frame.
    fn ordinal_at(&self, t: Tick) -> Option<u64>;
    /// The frames' size in pixels, width then height: it gives tiles their aspect.
    fn size(&self) -> [u32; 2];
    /// Frame `ordinal`'s picture at `size`; none while it is not decoded (the host repaints when it is) or for an
    /// ordinal past the index.
    fn picture(&self, ordinal: u64, size: PictureSize) -> Option<Arc<Picture>>;

    /// The frame shown at `t`: the last one starting at or before it, while its span lasts.
    fn frame_at(&self, t: Tick) -> Option<FrameRef> {
        let f = self.frame(self.ordinal_at(t)?)?;
        (f.span.start() <= t && (t < f.span.end() || f.span.is_instant())).then_some(f)
    }
}

/// A fixed-rate frame index: frame `i` at `start + i · period`.
///
/// A host whose frames come at a constant rate (a camera, a proxy, frames extracted at 2 per second)
/// answers [FrameSource]'s index calls from it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FixedRate {
    /// Where frame 0 is and the exact period.
    pub timing: SeriesTiming,
    /// Frames indexed.
    pub len: u64,
    /// Keyframes every this many frames, from frame 0; 0 or 1: every frame.
    pub keyframe_every: u64,
}

impl FixedRate {
    /// Frame `ordinal`: its span rounded down to whole ticks at both ends, so spans tile without gaps.
    pub fn frame(&self, ordinal: u64) -> Option<FrameRef> {
        if ordinal >= self.len {
            return None;
        }
        let start = self.timing.tick_of_rounded(Index::new(ordinal), Rounding::Floor)?;
        let end = self.timing.tick_of_rounded(Index::new(ordinal.checked_add(1)?), Rounding::Floor)?;
        let keyframe = self.keyframe_every <= 1 || ordinal.is_multiple_of(self.keyframe_every);
        Some(FrameRef { ordinal, span: TickSpan::new(start, end)?, keyframe })
    }

    /// The last frame starting at or before `t`; none before frame 0. Past the last frame, the last.
    pub fn ordinal_at(&self, t: Tick) -> Option<u64> {
        let last = self.len.checked_sub(1)?;
        let i = self.timing.index_at(t, Rounding::Floor)?.get();
        // the span's start is rounded down, so the frame at `i + 1` may start at `t` already
        let i = if self.frame(i + 1).is_some_and(|f| f.span.start() <= t) {
            i + 1
        } else {
            i
        };
        Some(i.min(last))
    }
}

/// Why frames could not be laid out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FramesError {
    /// The source's frames count another clock than the view's reference clock.
    Clock {
        /// The view's reference clock.
        view: ClockKey,
        /// The source's clock.
        source: ClockKey,
    },
    /// The source's frame size has a side of 0.
    NoSize,
    /// The window's ends are past the clock's ticks.
    Overflow,
}

impl core::fmt::Display for FramesError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Clock { view, source } => {
                write!(
                    f,
                    "the frames count clock {} and the view clock {}: a clock map is not composed yet",
                    source.0, view.0
                )
            }
            Self::NoSize => f.write_str("the frame source gives a size of 0"),
            Self::Overflow => f.write_str("the window lies past the clock's ticks"),
        }
    }
}

impl std::error::Error for FramesError {}
