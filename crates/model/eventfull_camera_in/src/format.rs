//! A camera's picture format: how its pixels are coded, their size, colour and rate.

use core::fmt;

use exact_units::units::Pixel;
use exact_units::{Bytes, Count, Nanos};
use shrink_wrap::prelude::*;

/// Most pixels a picture's side has: a driver that answers more is refused.
pub const SIDE_MAX: Count<Pixel, u32> = Count::new(8192);

/// One second.
const SECOND: Nanos<u64> = Nanos::new(1_000_000_000);

/// Two intervals closer than one part in so many are the same.
const SAME_PARTS: u128 = 5_000;

/// Which code a camera's pixels come in, by the four characters Video4Linux and most media systems use.
#[derive_shrink_wrap(borrowed, owned, derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord))]
pub struct FourCc {
    /// The four characters, the first in the lowest byte.
    pub code: u32,
}

impl FourCc {
    /// Motion JPEG: each frame a JPEG picture of its own. Many cameras leave the standard Huffman tables out of it.
    pub const MJPG: Self = Self::new(*b"MJPG");
    /// JPEG pictures, each a whole file.
    pub const JPEG: Self = Self::new(*b"JPEG");
    /// H.264 with start codes.
    pub const H264: Self = Self::new(*b"H264");
    /// YUV 4:2:2 in one plane, two bytes a pixel: Y, U, Y, V.
    pub const YUYV: Self = Self::new(*b"YUYV");
    /// YUV 4:2:0 in two planes: Y, then U and V interleaved.
    pub const NV12: Self = Self::new(*b"NV12");
    /// Luma alone, a byte a pixel.
    pub const GREY: Self = Self::new(*b"GREY");

    /// The code of `characters`.
    pub const fn new(characters: [u8; 4]) -> Self {
        Self { code: u32::from_le_bytes(characters) }
    }

    /// Whether each frame is a JPEG picture.
    pub fn is_jpeg(self) -> bool {
        self == Self::MJPG || self == Self::JPEG
    }

    /// Bytes a raw picture of `height` rows takes, `stride` bytes a row; `None` for a coded format and for a raw one
    /// not known here.
    pub fn raw_bytes(self, stride: Bytes<u32>, height: Count<Pixel, u32>) -> Option<Bytes<u64>> {
        let luma = u64::from(stride.get()).checked_mul(u64::from(height.get()))?;
        match self {
            Self::YUYV | Self::GREY => Some(Bytes::new(luma)),
            Self::NV12 => {
                let chroma = u64::from(stride.get()).checked_mul(u64::from(height.get().div_ceil(2)))?;
                luma.checked_add(chroma).map(Bytes::new)
            }
            _ => None,
        }
    }
}

/// `MJPG`; a character that is not printable as `?`.
impl fmt::Display for FourCc {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for byte in self.code.to_le_bytes() {
            let shown = if byte.is_ascii_graphic() || byte == b' ' {
                char::from(byte)
            } else {
                '?'
            };
            write!(f, "{shown}")?;
        }
        Ok(())
    }
}

impl fmt::Debug for FourCc {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "FourCc({self}, {:#010x})", self.code)
    }
}

/// The time from one frame to the next, a fraction of a second: 1/30 is 30 frames a second.
///
/// Neither part is 0: such an interval is not made, not written and not read.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq, Hash), validate = Interval::validate)]
pub struct Interval {
    num: u32,
    den: u32,
}

impl Interval {
    fn validate(&self) -> Result<(), shrink_wrap::Error> {
        if self.num == 0 || self.den == 0 {
            Err(shrink_wrap::Error::SubtypeOutOfRange)
        } else {
            Ok(())
        }
    }

    /// `num`/`den` seconds a frame; `None` when either is 0.
    pub const fn new(num: u32, den: u32) -> Option<Self> {
        if num == 0 || den == 0 { None } else { Some(Self { num, den }) }
    }

    /// The interval of `span` a frame, to the nanosecond; `None` for 0 and for more than 4.29 s.
    pub fn of(span: Nanos<u64>) -> Option<Self> {
        Self::new(u32::try_from(span.get()).ok()?, 1_000_000_000)
    }

    /// Seconds, over [Self::den].
    pub const fn num(self) -> u32 {
        self.num
    }

    /// What [Self::num] is divided by.
    pub const fn den(self) -> u32 {
        self.den
    }

    /// The interval in nanoseconds, rounded down.
    pub fn nanos(self) -> Nanos<u64> {
        Nanos::new(u64::from(self.num) * SECOND.get() / u64::from(self.den))
    }

    /// Frames a second.
    pub fn frames_a_second(self) -> f64 {
        f64::from(self.den) / f64::from(self.num)
    }

    /// Whether both are the same time, to 200 parts in a million: 1/30 and 2/60 are, and so is the 0.0333333 s a
    /// driver that counts in 100 ns makes of 1/30. 1001/30000 is another.
    pub fn same(self, other: Self) -> bool {
        let (a, b) = (u128::from(self.num) * u128::from(other.den), u128::from(other.num) * u128::from(self.den));
        a.abs_diff(b) * SAME_PARTS <= b
    }

    /// Whether this one is shorter than `other`.
    pub fn shorter(self, other: Self) -> bool {
        u64::from(self.num) * u64::from(other.den) < u64::from(other.num) * u64::from(self.den)
    }
}

/// `30/s`, `29.97/s`.
impl fmt::Display for Interval {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let rate = (self.frames_a_second() * 100.0).round() / 100.0;
        write!(f, "{rate}/s")
    }
}

/// Which colours a picture's numbers mean, as the driver says it; what the driver leaves open stays open.
///
/// A driver that states only [Self::space] means the usual matrix, range and transfer of that space.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default))]
pub struct Colour {
    /// The primaries, and the usual of the rest.
    pub space: ColourSpace,
    /// How Y, U and V come from red, green and blue.
    pub matrix: ColourMatrix,
    /// Which values the samples span.
    pub range: ColourRange,
    /// How light became a number.
    pub transfer: ColourTransfer,
}

/// The primaries of a picture's colours.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default), ww_repr = u4)]
pub enum ColourSpace {
    /// The driver does not say.
    #[default]
    Unstated,
    /// SMPTE 170M: standard definition, NTSC.
    Smpte170M,
    /// SMPTE 240M.
    Smpte240M,
    /// ITU-R BT.709: high definition.
    Bt709,
    /// ITU-R BT.470 system M.
    Bt470M,
    /// ITU-R BT.470 systems B and G: standard definition, PAL.
    Bt470Bg,
    /// JPEG: sRGB's primaries, the matrix of BT.601, the full range.
    Jpeg,
    /// The primaries of sRGB: most webcams.
    Srgb,
    /// opRGB (Adobe RGB).
    OpRgb,
    /// ITU-R BT.2020: ultra high definition.
    Bt2020,
    /// DCI-P3.
    DciP3,
    /// The sensor's own, not converted.
    Raw,
    /// One the driver names by a number not known here.
    Other {
        /// The driver's number.
        code: u32,
    },
}

/// How Y, U and V come from red, green and blue.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default), ww_repr = u4)]
pub enum ColourMatrix {
    /// The driver does not say.
    #[default]
    Unstated,
    /// ITU-R BT.601: standard definition, and JPEG.
    Bt601,
    /// ITU-R BT.709: high definition.
    Bt709,
    /// ITU-R BT.2020, non-constant luminance.
    Bt2020,
    /// ITU-R BT.2020, constant luminance.
    Bt2020Constant,
    /// SMPTE 240M.
    Smpte240M,
    /// xvYCC over BT.601.
    Xv601,
    /// xvYCC over BT.709.
    Xv709,
    /// One the driver names by a number not known here.
    Other {
        /// The driver's number.
        code: u32,
    },
}

/// Which values a picture's samples span.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default), ww_repr = u4)]
pub enum ColourRange {
    /// The driver does not say.
    #[default]
    Unstated,
    /// Y from 16 to 235, U and V from 16 to 240.
    Limited,
    /// Every sample from 0 to 255.
    Full,
    /// One the driver names by a number not known here.
    Other {
        /// The driver's number.
        code: u32,
    },
}

/// How light became a number.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default), ww_repr = u4)]
pub enum ColourTransfer {
    /// The driver does not say.
    #[default]
    Unstated,
    /// ITU-R BT.709.
    Bt709,
    /// sRGB.
    Srgb,
    /// opRGB (Adobe RGB).
    OpRgb,
    /// SMPTE 240M.
    Smpte240M,
    /// None: the numbers are in proportion to the light.
    Linear,
    /// DCI-P3.
    DciP3,
    /// SMPTE ST 2084, the perceptual quantiser of high dynamic range.
    Pq,
    /// One the driver names by a number not known here.
    Other {
        /// The driver's number.
        code: u32,
    },
}

/// The format a camera's frames come in, as its driver set it.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq, Hash))]
pub struct Format {
    /// How the pixels are coded.
    pub pixels: FourCc,
    /// Pixels a row.
    pub width: Count<Pixel, u32>,
    /// Rows.
    pub height: Count<Pixel, u32>,
    /// The time from frame to frame the driver promises; `None` where it tells none. A camera may lengthen it in dim
    /// light ([crate::Event::RateChanged]).
    pub interval: Option<Interval>,
    /// Bytes from one row to the next, of a raw format; `None` for a coded one.
    pub stride: Option<Bytes<u32>>,
    /// What the numbers mean as colours.
    pub colour: Colour,
}

/// `MJPG 1920x1080 at 30/s`.
impl fmt::Display for Format {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}x{}", self.pixels, self.width.get(), self.height.get())?;
        match self.interval {
            Some(interval) => write!(f, " at {interval}"),
            None => Ok(()),
        }
    }
}

/// The format a stream is asked for. It is opened exactly so, or refused: nothing is scaled or converted.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq, Hash))]
pub struct Ask {
    /// How the pixels are coded.
    pub pixels: FourCc,
    /// Pixels a row.
    pub width: Count<Pixel, u32>,
    /// Rows.
    pub height: Count<Pixel, u32>,
    /// The time from frame to frame; `None` takes what the camera is set to.
    pub interval: Option<Interval>,
}

impl Ask {
    /// Frames of `pixels` in `width` × `height`, `frames` a second; 0 leaves the rate to the camera.
    pub const fn new(pixels: FourCc, width: u32, height: u32, frames: u32) -> Self {
        Self {
            pixels,
            width: Count::new(width),
            height: Count::new(height),
            interval: Interval::new(1, frames),
        }
    }

    /// Whether `format` is what was asked.
    pub fn met_by(&self, format: &Format) -> bool {
        let rate = match (self.interval, format.interval) {
            (Some(asked), Some(set)) => asked.same(set),
            (Some(_), None) => false,
            (None, _) => true,
        };
        self.pixels == format.pixels && self.width == format.width && self.height == format.height && rate
    }
}

/// `MJPG 1920x1080 at 30/s`.
impl fmt::Display for Ask {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}x{}", self.pixels, self.width.get(), self.height.get())?;
        match self.interval {
            Some(interval) => write!(f, " at {interval}"),
            None => Ok(()),
        }
    }
}

/// The lengths a picture's side can have: `min`, then every `step` up to `max`. One length has `min` equal to `max`.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq, Hash))]
pub struct Side {
    /// The shortest.
    pub min: Count<Pixel, u32>,
    /// The longest.
    pub max: Count<Pixel, u32>,
    /// From one length to the next; 1 or more.
    pub step: Count<Pixel, u32>,
}

impl Side {
    /// One length.
    pub const fn one(length: Count<Pixel, u32>) -> Self {
        Self { min: length, max: length, step: Count::new(1) }
    }

    /// Whether the side can be `length`.
    pub fn takes(&self, length: Count<Pixel, u32>) -> bool {
        let past = length.get().checked_sub(self.min.get());
        length.get() <= self.max.get() && past.is_some_and(|past| past.checked_rem(self.step.get()).unwrap_or(past) == 0)
    }
}

/// The intervals from `min` to `max` a camera takes at one size; one interval has them equal.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq, Hash))]
pub struct IntervalRange {
    /// The shortest: the highest rate.
    pub min: Interval,
    /// The longest.
    pub max: Interval,
}

impl IntervalRange {
    /// Whether the camera takes `asked`.
    pub fn takes(&self, asked: Interval) -> bool {
        asked.same(self.min) || asked.same(self.max) || (self.min.shorter(asked) && asked.shorter(self.max))
    }
}

/// One size of one pixel format a camera offers, with its rates.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, PartialEq, Eq))]
pub struct Offer<'i> {
    /// How the pixels are coded.
    pub pixels: FourCc,
    /// The format's name, as the driver gives it (`Motion-JPEG`).
    pub name: &'i str,
    /// Whether the pixels are compressed.
    pub compressed: bool,
    /// Pixels a row.
    pub width: Side,
    /// Rows.
    pub height: Side,
    /// The times from frame to frame at this size; empty where the driver tells none.
    pub intervals: RefVec<'i, IntervalRange>,
}

impl OfferOwned {
    /// Whether the camera offers what `ask` names. A size without intervals takes any.
    pub fn takes(&self, ask: &Ask) -> bool {
        let rate = |asked: Interval| self.intervals.is_empty() || self.intervals.iter().any(|range| range.takes(asked));
        self.pixels == ask.pixels && self.width.takes(ask.width) && self.height.takes(ask.height) && ask.interval.is_none_or(rate)
    }
}
