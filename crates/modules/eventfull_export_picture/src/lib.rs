//! A view as a PNG or SVG picture (TL-61).
//!
//! A picture is made from what the app paints, not from a track, so it is no module of the export contract: it shares
//! only the file writing, `to_file` of [eventfull_export_host].
//!
//! 1. [Offscreen] lays the view out again without a window, at a [PictureSize] of the person's choice, with a line below
//!    it that says where it is from. One pass runs per frame of the app until the view has what it shows.
//! 2. For a PNG, [Offscreen::render] draws all of it and a [Readback] is polled once a frame until the [Pixels] are
//!    there. [save_png] compresses them on a thread of the app's.
//! 3. For an SVG, [Drawing::new] turns the shapes into elements. What has no shape, such as a waveform the GPU draws, is
//!    rendered as for a PNG and embedded; [Drawing::pictured] names it. [save_svg] writes the file.
//!
//! For a film, [Offscreen::next_frame] goes on after each frame, [Offscreen::render_into] draws into a [FrameRing] that
//! uses its memory of the GPU again, and `eventfull_export_video` writes the frames.
//!
//! PNG follows the PNG Specification, Third Edition (W3C), SVG follows Scalable Vector Graphics 1.1, Second Edition
//! (W3C).

mod png;
mod shapes;
mod svg;

pub use crate::png::{FrameRing, LAYOUT_PASSES_MAX, Offscreen, Painted, Pixels, RING_FRAMES_MAX, Readback, Readiness, save_png, write_png};
pub use crate::shapes::{Drawing, PICTURE_REGIONS_MAX, Pictured, SVG_POINTS_MAX, SVG_SHAPES_MAX};
pub use crate::svg::{MissingPixels, save_svg, write_svg};
/// How a write is paced and stopped, and how it fails.
pub use eventfull_export_host::{ExportError, Pace, Progress};

use egui::Vec2;
use egui_wgpu::wgpu;

/// A picture being made goes with its view to a window on another thread.
#[cfg(not(target_arch = "wasm32"))]
const _: () = {
    const fn sendable<T: Send>() {}
    sendable::<Offscreen>();
    sendable::<Readback>();
    sendable::<FrameRing>();
    sendable::<Drawing>();
    sendable::<Pixels>();
};

/// The longest side of a picture, in pixels.
pub const PICTURE_SIDE_MAX: u32 = 16_384;

/// The bytes of one pixel, RGBA.
pub(crate) const PIXEL_BYTES: u32 = 4;

/// The size a view is laid out at, and how many pixels each of its points takes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PictureSize {
    points: Vec2,
    scale: f32,
    pixels: [u32; 2],
}

impl PictureSize {
    /// A picture of `points`, with `scale` pixels to a point.
    ///
    /// # Errors
    ///
    /// When a side is empty or over [PICTURE_SIDE_MAX].
    pub fn new(points: Vec2, scale: f32) -> Result<Self, PictureError> {
        let sides = points * scale;
        if !(sides.is_finite() && scale > 0.0 && sides.x > 0.0 && sides.y > 0.0) {
            return Err(PictureError::Empty);
        }
        // The cast saturates, so a huge side stays over the limit.
        let pixels = [sides.x.ceil() as u32, sides.y.ceil() as u32];
        if pixels.iter().any(|side| *side > PICTURE_SIDE_MAX) {
            return Err(PictureError::TooLarge { pixels });
        }
        Ok(Self { points, scale, pixels })
    }

    /// Checks the size against what a GPU takes.
    ///
    /// # Errors
    ///
    /// When a side is over the GPU's own limit, or the whole picture over what it gives back at once.
    pub fn fits(&self, limits: &wgpu::Limits) -> Result<(), PictureError> {
        let side_max = limits.max_texture_dimension_2d;
        if self.pixels.iter().any(|side| *side > side_max) {
            return Err(PictureError::GpuSide { pixels: self.pixels, side_max });
        }
        let [_, height] = self.pixels;
        let bytes = u64::from(self.row_bytes()) * u64::from(height);
        if bytes > limits.max_buffer_size {
            return Err(PictureError::GpuMemory { bytes, bytes_max: limits.max_buffer_size });
        }
        Ok(())
    }

    /// The size in points.
    pub fn points(&self) -> Vec2 {
        self.points
    }

    /// The pixels a point takes.
    pub fn scale(&self) -> f32 {
        self.scale
    }

    /// The width and the height in pixels.
    pub fn pixels(&self) -> [u32; 2] {
        self.pixels
    }

    /// The bytes of a row as the GPU copies it: a whole number of its alignment.
    pub(crate) fn row_bytes(&self) -> u32 {
        let [width, _] = self.pixels;
        (width * PIXEL_BYTES).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT)
    }
}

/// A fact a picture carries, such as the track it shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PictureFact {
    /// What it is about, such as "Track".
    pub name: String,
    /// What it says.
    pub value: String,
}

/// Why a picture is not made.
#[derive(Debug)]
#[non_exhaustive]
pub enum PictureError {
    /// The size or the scale is not above zero.
    Empty,
    /// A side is over [PICTURE_SIDE_MAX].
    TooLarge {
        /// The width and the height asked.
        pixels: [u32; 2],
    },
    /// A side is over the GPU's own limit.
    GpuSide {
        /// The width and the height asked.
        pixels: [u32; 2],
        /// The longest side the GPU draws.
        side_max: u32,
    },
    /// The picture takes more memory than the GPU gives back at once.
    GpuMemory {
        /// What it takes.
        bytes: u64,
        /// What the GPU gives.
        bytes_max: u64,
    },
    /// The view did not have what it shows after [LAYOUT_PASSES_MAX] passes.
    NotReady,
    /// The GPU did not draw it.
    Draw(wgpu::Error),
    /// The GPU did not answer.
    Poll(wgpu::PollError),
    /// The drawn picture could not be read.
    Read(wgpu::BufferAsyncError),
    /// The memory of the drawn picture could not be reached.
    Reach(wgpu::MapRangeError),
    /// The GPU dropped the picture before it answered.
    Lost,
    /// The view has more shapes than [SVG_SHAPES_MAX].
    TooManyShapes,
    /// The curves of the view have more points than [SVG_POINTS_MAX].
    TooManyPoints,
}

impl std::fmt::Display for PictureError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Empty => f.write_str("the width, the height and the scale must be above zero"),
            Self::TooLarge { pixels: [width, height] } => {
                write!(f, "{width} × {height} pixels are too many: a side takes {PICTURE_SIDE_MAX} at most")
            }
            Self::GpuSide { pixels: [width, height], side_max } => {
                write!(f, "{width} × {height} pixels are too many for this GPU: it draws {side_max} to a side at most")
            }
            Self::GpuMemory { bytes, bytes_max } => {
                let mib = |bytes: u64| bytes.div_ceil(1 << 20);
                write!(f, "the picture takes {} MiB, and this GPU gives {} MiB at once", mib(*bytes), mib(*bytes_max))
            }
            Self::NotReady => f.write_str("the view did not finish loading what it shows"),
            Self::Draw(_) => f.write_str("the GPU did not draw the picture"),
            Self::Poll(_) => f.write_str("the GPU did not answer"),
            Self::Read(_) | Self::Reach(_) => f.write_str("the drawn picture could not be read from the GPU"),
            Self::Lost => f.write_str("the GPU dropped the picture"),
            Self::TooManyShapes => {
                write!(f, "the view has more than {SVG_SHAPES_MAX} shapes, too many for an SVG; a PNG takes any number")
            }
            Self::TooManyPoints => {
                write!(f, "the curves have more than {SVG_POINTS_MAX} points, too many for an SVG; a PNG takes any number")
            }
        }
    }
}

impl std::error::Error for PictureError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Draw(error) => Some(error),
            Self::Poll(error) => Some(error),
            Self::Read(error) => Some(error),
            Self::Reach(error) => Some(error),
            _ => None,
        }
    }
}
