//! A picture as JPEG bytes.

use eventfull_picture::{Picture, PixelFormat};
use image::ExtendedColorType;
use image::codecs::jpeg::JpegEncoder;

use crate::ImageError;

/// The lowest JPEG quality.
pub const JPEG_QUALITY_MIN: u8 = 1;
/// The highest JPEG quality.
pub const JPEG_QUALITY_MAX: u8 = 100;

/// `picture` as a JPEG in memory at `quality`, 1 to 100.
///
/// Gray pictures give a one-channel JPEG, RGB and RGBA three channels: JPEG has no alpha, so an RGBA picture's
/// alpha is dropped.
///
/// # Errors
///
/// A quality out of range, a YUV picture (convert it first), or an encoder error.
pub fn encode_jpeg(picture: &Picture, quality: u8) -> Result<Vec<u8>, ImageError> {
    if !(JPEG_QUALITY_MIN..=JPEG_QUALITY_MAX).contains(&quality) {
        return Err(ImageError::Quality(quality));
    }
    let format = picture.format();
    let (color, texel) = match format {
        PixelFormat::Gray => (ExtendedColorType::L8, 1),
        PixelFormat::Rgb => (ExtendedColorType::Rgb8, 3),
        PixelFormat::Rgba => (ExtendedColorType::Rgb8, 4),
        other => return Err(ImageError::Yuv(other)),
    };
    let (w, h) = (picture.width(), picture.height());
    let plane = picture.planes().first().ok_or(ImageError::Format)?;
    let row = (w * texel) as usize;
    // the samples the encoder takes, rows tight: a stride's extra bytes and an RGBA picture's alpha are dropped
    let mut data = Vec::with_capacity((w * h * texel.min(3)) as usize);
    for y in 0..h as usize {
        let start = y * plane.stride as usize;
        let line = plane.data.get(start..start + row).ok_or(ImageError::Format)?;
        if format == PixelFormat::Rgba {
            data.extend(line.as_chunks::<4>().0.iter().flat_map(|&[r, g, b, _]| [r, g, b]));
        } else {
            data.extend_from_slice(line);
        }
    }
    let mut out = Vec::new();
    let encoder = JpegEncoder::new_with_quality(&mut out, quality);
    image::ImageEncoder::write_image(encoder, &data, w, h, color).map_err(ImageError::Encode)?;
    Ok(out)
}
