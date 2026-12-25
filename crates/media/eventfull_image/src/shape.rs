//! A still scaled to a size and converted to a pixel format.

use eventfull_picture::{Matrix, Picture, PixelFormat, Plane, Range, YuvColour};
use image::imageops::{FilterType, resize};
use image::{GrayImage, RgbaImage};

use crate::ImageError;

/// The colour the YUV outputs are converted with: BT.709, limited range, what video carries.
const YUV: YuvColour = YuvColour { matrix: Matrix::Bt709, range: Range::Limited };

/// `src` as `width` by `height` pixels in `format`. The picture itself when nothing changes.
pub(crate) fn shaped(src: &Picture, width: u32, height: u32, format: PixelFormat) -> Result<Picture, ImageError> {
    let same_size = src.width() == width && src.height() == height;
    if same_size && src.format() == format {
        return Ok(src.clone());
    }
    if src.format() == PixelFormat::Gray && format == PixelFormat::Gray {
        let g = GrayImage::from_raw(src.width(), src.height(), tight(src)?).ok_or(ImageError::Format)?;
        let g = resize(&g, width, height, FilterType::Triangle);
        return pack(width, height, PixelFormat::Gray, src.colour(), g.into_raw());
    }
    let rgba = RgbaImage::from_raw(src.width(), src.height(), to_rgba(src)?).ok_or(ImageError::Format)?;
    let rgba = if same_size {
        rgba
    } else {
        resize(&rgba, width, height, FilterType::Triangle)
    };
    let px = rgba.as_raw().as_chunks::<4>().0;
    match format {
        PixelFormat::Rgba => pack(width, height, format, src.colour(), px.as_flattened().to_vec()),
        PixelFormat::Rgb => pack(width, height, format, src.colour(), px.iter().flat_map(|&[r, g, b, _]| [r, g, b]).collect()),
        PixelFormat::Gray => pack(width, height, format, src.colour(), px.iter().map(|p| luma(*p, Matrix::Bt601, false)).collect()),
        PixelFormat::I420 | PixelFormat::Nv12 => yuv(px, width, height, format),
    }
}

/// `src`'s samples, rows tight.
fn tight(src: &Picture) -> Result<Vec<u8>, ImageError> {
    let w = src.width() as usize * src.format().texel_bytes(0) as usize;
    let plane = src.planes().first().ok_or(ImageError::Format)?;
    let mut v = Vec::with_capacity(w * src.height() as usize);
    for y in 0..src.height() as usize {
        let start = y * plane.stride as usize;
        v.extend_from_slice(plane.data.get(start..start + w).ok_or(ImageError::Format)?);
    }
    Ok(v)
}

/// `src` as RGBA bytes, rows tight; gray and RGB only (what a still is).
fn to_rgba(src: &Picture) -> Result<Vec<u8>, ImageError> {
    let t = tight(src)?;
    match src.format() {
        PixelFormat::Gray => Ok(t.iter().flat_map(|&y| [y, y, y, 255]).collect()),
        PixelFormat::Rgb => Ok(t.as_chunks::<3>().0.iter().flat_map(|&[r, g, b]| [r, g, b, 255]).collect()),
        PixelFormat::Rgba => Ok(t),
        other => Err(ImageError::Yuv(other)),
    }
}

fn pack(width: u32, height: u32, format: PixelFormat, colour: YuvColour, data: Vec<u8>) -> Result<Picture, ImageError> {
    let stride = width * format.texel_bytes(0);
    Picture::new(width, height, format, colour, vec![Plane { data, stride }]).map_err(ImageError::Picture)
}

/// Luma 0 to 255 of RGB pixel `p` (`limited`: 16 to 235) by `matrix`.
fn luma([r, g, b, _]: [u8; 4], matrix: Matrix, limited: bool) -> u8 {
    let (kr, kb) = coefficients(matrix);
    let y = kr * f32::from(r) + (1.0 - kr - kb) * f32::from(g) + kb * f32::from(b);
    let y = if limited { 16.0 + y * 219.0 / 255.0 } else { y };
    y.round().clamp(0.0, 255.0) as u8
}

fn coefficients(matrix: Matrix) -> (f32, f32) {
    match matrix {
        Matrix::Bt601 => (0.299, 0.114),
        Matrix::Bt709 => (0.2126, 0.0722),
        Matrix::Bt2020 => (0.2627, 0.0593),
    }
}

/// I420 or NV12 from `rgba`, BT.709 limited, chroma averaged over each 2 x 2 block.
fn yuv(rgba: &[[u8; 4]], width: u32, height: u32, format: PixelFormat) -> Result<Picture, ImageError> {
    let (w, h) = (width as usize, height as usize);
    let (kr, kb) = coefficients(YUV.matrix);
    let y_plane: Vec<u8> = rgba.iter().map(|p| luma(*p, YUV.matrix, true)).collect();
    let (cw, ch) = (w.div_ceil(2), h.div_ceil(2));
    let mut cb = Vec::with_capacity(cw * ch);
    let mut cr = Vec::with_capacity(cw * ch);
    for by in 0..ch {
        for bx in 0..cw {
            let mut sum = [0.0_f32; 3];
            let mut n = 0.0;
            for y in (2 * by)..(2 * by + 2).min(h) {
                for x in (2 * bx)..(2 * bx + 2).min(w) {
                    let [r, g, b, _] = *rgba.get(y * w + x).ok_or(ImageError::Format)?;
                    for (s, c) in sum.iter_mut().zip([r, g, b]) {
                        *s += f32::from(c);
                    }
                    n += 1.0;
                }
            }
            let [r, g, b] = sum.map(|s| s / n);
            let y = kr * r + (1.0 - kr - kb) * g + kb * b;
            let q = |v: f32| (128.0 + 224.0 / 255.0 * v).round().clamp(0.0, 255.0) as u8;
            cb.push(q((b - y) / (2.0 - 2.0 * kb)));
            cr.push(q((r - y) / (2.0 - 2.0 * kr)));
        }
    }
    let luma = Plane { data: y_plane, stride: width };
    let planes = if format == PixelFormat::I420 {
        vec![luma, Plane { data: cb, stride: cw as u32 }, Plane { data: cr, stride: cw as u32 }]
    } else {
        let uv = cb.iter().zip(&cr).flat_map(|(u, v)| [*u, *v]).collect();
        vec![luma, Plane { data: uv, stride: 2 * cw as u32 }]
    };
    Picture::new(width, height, format, YUV, planes).map_err(ImageError::Picture)
}
