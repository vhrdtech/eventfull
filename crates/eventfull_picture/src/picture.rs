//! A decoded picture: its pixel format, its colour and its checked planes.

use alloc::vec::Vec;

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
    /// One plane of luma, a byte a pixel, from 0 to 255.
    Gray,
    /// One plane, red, green and blue, three bytes a pixel, from 0 to 255.
    Rgb,
    /// One plane, red, green, blue and alpha, four bytes a pixel, from 0 to 255.
    Rgba,
}

impl PixelFormat {
    /// Planes of a picture.
    pub fn planes(self) -> usize {
        match self {
            Self::I420 => 3,
            Self::Nv12 => 2,
            Self::Gray | Self::Rgb | Self::Rgba => 1,
        }
    }

    /// Bytes a texel of plane `plane` takes.
    pub fn texel_bytes(self, plane: usize) -> u32 {
        match (self, plane) {
            (Self::Nv12, 1) => 2,
            (Self::Rgb, _) => 3,
            (Self::Rgba, _) => 4,
            _ => 1,
        }
    }

    /// Whether its samples are YUV, so a [YuvColour] turns them into RGB.
    pub fn is_yuv(self) -> bool {
        matches!(self, Self::I420 | Self::Nv12)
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
    /// ITU-R BT.2020, non-constant luminance: ultra high definition.
    Bt2020,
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

/// How a picture's YUV samples turn into RGB; for a gray or RGB picture, the colour it was converted from.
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

impl core::error::Error for PictureError {}

/// A decoded picture in planes, checked: every plane holds its rows.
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

    /// Texels across and down of plane `plane`: the picture's size for luma and single-plane formats, half of it
    /// rounded up for chroma.
    pub fn plane_size(&self, plane: usize) -> [u32; 2] {
        if plane == 0 {
            [self.width, self.height]
        } else {
            [self.width.div_ceil(2), self.height.div_ceil(2)]
        }
    }
}
