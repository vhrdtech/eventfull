//! eventfull_image: stills decoded, read as a video and encoded to JPEG.

#![allow(clippy::missing_panics_doc, reason = "test helpers")]
#![expect(clippy::indexing_slicing, reason = "tests index what they built; a wrong index is a failed test")]

mod still_codecs;
mod stills;

use std::sync::Arc;

use eventfull_picture::{Picture, PixelFormat, Plane, YuvColour};

/// A `w` by `h` RGB picture whose pixel (x, y) is `f(x, y)`.
pub fn rgb(w: u32, h: u32, f: impl Fn(u32, u32) -> [u8; 3]) -> Picture {
    let f = &f;
    let data = (0..h).flat_map(|y| (0..w).flat_map(move |x| f(x, y))).collect();
    Picture::new(w, h, PixelFormat::Rgb, YuvColour::default(), vec![Plane { data, stride: 3 * w }]).expect("valid")
}

/// The picture's first plane's pixel `(x, y)`, its channels.
pub fn px(p: &Picture, x: u32, y: u32) -> Vec<u8> {
    let n = p.format().texel_bytes(0) as usize;
    let plane = &p.planes()[0];
    let o = y as usize * plane.stride as usize + x as usize * n;
    plane.data[o..o + n].to_vec()
}

/// A PNG of `p` (RGB or gray only).
pub fn png(p: &Picture) -> Vec<u8> {
    use image::ExtendedColorType::{L8, Rgb8, Rgba8};
    let color = match p.format() {
        PixelFormat::Gray => L8,
        PixelFormat::Rgb => Rgb8,
        PixelFormat::Rgba => Rgba8,
        other => panic!("{other:?}"),
    };
    let mut out = Vec::new();
    image::ImageEncoder::write_image(image::codecs::png::PngEncoder::new(&mut out), &p.planes()[0].data, p.width(), p.height(), color)
        .expect("png");
    out
}

pub fn arc(p: Picture) -> Arc<Picture> {
    Arc::new(p)
}
