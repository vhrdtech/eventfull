//! PNG and JPEG bytes as pictures, and pictures as JPEG.

use eventfull_image::{ImageError, decode_picture, encode_jpeg};
use eventfull_picture::{Matrix, PixelFormat, Plane, Range, YuvColour};

use crate::{png, px, rgb};

#[test]
fn a_png_decodes_to_the_pixels_it_holds() {
    let p = rgb(5, 3, |x, y| [x as u8 * 40, y as u8 * 90, 7]);
    let d = decode_picture(&png(&p)).expect("decodes");
    assert_eq!((d.width(), d.height(), d.format()), (5, 3, PixelFormat::Rgb));
    assert_eq!(d.colour(), YuvColour::default());
    for (x, y) in [(0, 0), (4, 2), (2, 1)] {
        assert_eq!(px(&d, x, y), px(&p, x, y));
    }
}

#[test]
fn a_gray_png_is_gray_and_one_with_alpha_is_rgba() {
    let g = eventfull_picture::Picture::new(
        2,
        2,
        PixelFormat::Gray,
        YuvColour::default(),
        vec![Plane { data: vec![0, 85, 170, 255], stride: 2 }],
    )
    .expect("valid");
    let d = decode_picture(&png(&g)).expect("decodes");
    assert_eq!(d.format(), PixelFormat::Gray);
    assert_eq!(px(&d, 1, 1), [255]);
    let a = eventfull_picture::Picture::new(
        1,
        1,
        PixelFormat::Rgba,
        YuvColour::default(),
        vec![Plane { data: vec![10, 20, 30, 128], stride: 4 }],
    )
    .expect("valid");
    let d = decode_picture(&png(&a)).expect("decodes");
    assert_eq!((d.format(), px(&d, 0, 0)), (PixelFormat::Rgba, vec![10, 20, 30, 128]));
}

/// Largest channel difference of the pixels of two pictures of one size and format.
fn worst(a: &eventfull_picture::Picture, b: &eventfull_picture::Picture) -> u8 {
    let mut m = 0;
    for y in 0..a.height() {
        for x in 0..a.width() {
            for (p, q) in px(a, x, y).iter().zip(px(b, x, y)) {
                m = m.max(p.abs_diff(q));
            }
        }
    }
    m
}

#[test]
fn encode_jpeg_round_trips_within_a_tolerance() {
    // a smooth gradient: JPEG keeps these closely
    let p = rgb(64, 48, |x, y| [(x * 4) as u8, (y * 5) as u8, 128]);
    let bytes = encode_jpeg(&p, 95).expect("encodes");
    assert_eq!(&bytes[..2], [0xff, 0xd8], "a JPEG's start marker");
    let d = decode_picture(&bytes).expect("decodes");
    assert_eq!((d.width(), d.height(), d.format()), (64, 48, PixelFormat::Rgb));
    assert_eq!(d.colour(), YuvColour { matrix: Matrix::Bt601, range: Range::Full }, "a JPEG's own colour");
    assert!(worst(&p, &d) <= 12, "worst channel error {}", worst(&p, &d));
    let rough = encode_jpeg(&p, 10).expect("encodes");
    assert!(rough.len() < bytes.len(), "a lower quality is smaller");
}

#[test]
fn encode_jpeg_takes_gray_rgba_and_strided_pictures() {
    let ramp: Vec<u8> = (0..64u32).map(|i| (i * 4) as u8).collect();
    // 8 x 8, rows 10 bytes apart: the two extra bytes are dropped
    let data: Vec<u8> = (0..8usize).flat_map(|y| ramp[y * 8..][..8].iter().copied().chain([9, 9])).collect();
    let g =
        eventfull_picture::Picture::new(8, 8, PixelFormat::Gray, YuvColour::default(), vec![Plane { data, stride: 10 }]).expect("valid");
    let d = decode_picture(&encode_jpeg(&g, 100).expect("encodes")).expect("decodes");
    assert_eq!(d.format(), PixelFormat::Gray, "one channel in, one out");
    assert!(px(&d, 3, 3)[0].abs_diff(ramp[3 * 8 + 3]) <= 6);

    let rgba = eventfull_picture::Picture::new(
        4,
        4,
        PixelFormat::Rgba,
        YuvColour::default(),
        vec![Plane { data: [200, 100, 50, 0].repeat(16), stride: 16 }],
    )
    .expect("valid");
    let d = decode_picture(&encode_jpeg(&rgba, 100).expect("encodes")).expect("decodes");
    assert_eq!(d.format(), PixelFormat::Rgb, "alpha dropped");
    assert!(px(&d, 1, 1).iter().zip([200, 100, 50]).all(|(a, b)| a.abs_diff(b) <= 6), "{:?}", px(&d, 1, 1));
}

#[test]
fn refusals_name_what_is_wrong() {
    let p = rgb(2, 2, |_, _| [0; 3]);
    assert!(matches!(encode_jpeg(&p, 0), Err(ImageError::Quality(0))));
    assert!(matches!(encode_jpeg(&p, 101), Err(ImageError::Quality(101))));
    let yuv = eventfull_picture::Picture::new(
        2,
        2,
        PixelFormat::Nv12,
        YuvColour::default(),
        vec![Plane { data: vec![0; 4], stride: 2 }, Plane { data: vec![128; 2], stride: 2 }],
    )
    .expect("valid");
    assert!(matches!(encode_jpeg(&yuv, 90), Err(ImageError::Yuv(PixelFormat::Nv12))));
    assert!(matches!(decode_picture(b"GIF89a not here"), Err(ImageError::Format)));
    assert!(matches!(decode_picture(&png(&p)[..20]), Err(ImageError::Decode(_))), "a cut PNG");
}
