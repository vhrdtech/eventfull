//! A PNG or a JPEG's bytes as a [Picture].

use eventfull_picture::{Matrix, PICTURE_SIDE_MAX, Picture, PictureError, PixelFormat, Plane, Range, YuvColour};
use image::{ColorType, DynamicImage, ImageFormat};

/// Why a still was refused.
#[derive(Debug)]
pub enum ImageError {
    /// The bytes are neither a PNG nor a JPEG.
    Format,
    /// The decoder refused the bytes.
    Decode(image::ImageError),
    /// The picture is not one a [Picture] holds (a side out of range).
    Picture(PictureError),
    /// A picture to encode is YUV: only gray, RGB and RGBA encode.
    Yuv(PixelFormat),
    /// A JPEG quality outside 1 to 100.
    Quality(u8),
    /// The encoder refused the picture.
    Encode(image::ImageError),
}

impl core::fmt::Display for ImageError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Format => f.write_str("not a PNG or a JPEG"),
            Self::Decode(e) => write!(f, "decode: {e}"),
            Self::Picture(e) => write!(f, "picture: {e}"),
            Self::Yuv(p) => write!(f, "a {p:?} picture does not encode: gray, RGB and RGBA only"),
            Self::Quality(q) => write!(f, "JPEG quality {q}: from 1 to 100"),
            Self::Encode(e) => write!(f, "encode: {e}"),
        }
    }
}

impl core::error::Error for ImageError {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        match self {
            Self::Decode(e) | Self::Encode(e) => Some(e),
            Self::Picture(e) => Some(e),
            _ => None,
        }
    }
}

/// A PNG's or a JPEG's `bytes` as a picture.
///
/// Gray for one channel, RGB for three, RGBA for any with alpha; 16-bit and float samples reduced to 8 bits. A JPEG's colour is BT.601 full range, what JPEG converts from; a PNG's the
/// default.
///
/// # Errors
///
/// Bytes of neither format, a decoder error, or a side past [PICTURE_SIDE_MAX].
pub fn decode_picture(bytes: &[u8]) -> Result<Picture, ImageError> {
    let format = image::guess_format(bytes).map_err(|_unknown| ImageError::Format)?;
    if !matches!(format, ImageFormat::Png | ImageFormat::Jpeg) {
        return Err(ImageError::Format);
    }
    let mut reader = image::ImageReader::with_format(std::io::Cursor::new(bytes), format);
    // refuse a huge picture before its pixels are allocated
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(PICTURE_SIDE_MAX);
    limits.max_image_height = Some(PICTURE_SIDE_MAX);
    reader.limits(limits);
    let img = reader.decode().map_err(ImageError::Decode)?;
    let colour = if format == ImageFormat::Jpeg {
        YuvColour { matrix: Matrix::Bt601, range: Range::Full }
    } else {
        YuvColour::default()
    };
    from_dynamic(img, colour)
}

/// `img` in the picture format closest to its channels.
fn from_dynamic(img: DynamicImage, colour: YuvColour) -> Result<Picture, ImageError> {
    let (w, h) = (img.width(), img.height());
    let (format, data) = match img.color() {
        ColorType::L8 | ColorType::L16 => (PixelFormat::Gray, img.into_luma8().into_raw()),
        ColorType::Rgb8 | ColorType::Rgb16 | ColorType::Rgb32F => (PixelFormat::Rgb, img.into_rgb8().into_raw()),
        _ => (PixelFormat::Rgba, img.into_rgba8().into_raw()),
    };
    let stride = w * format.texel_bytes(0);
    Picture::new(w, h, format, colour, vec![Plane { data, stride }]).map_err(ImageError::Picture)
}
