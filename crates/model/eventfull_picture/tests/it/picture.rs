//! Pictures checked: every plane holds its rows.

use eventfull_picture::{Picture, PictureError, PixelFormat, Plane, YuvColour};

fn plane(w: u32, h: u32) -> Plane {
    Plane { data: vec![128; (w * h) as usize], stride: w }
}

#[test]
fn a_picture_is_refused_unless_its_planes_hold_its_rows() {
    let ok = |w, h, planes| Picture::new(w, h, PixelFormat::I420, YuvColour::default(), planes);
    assert!(ok(5, 3, vec![plane(5, 3), plane(3, 2), plane(3, 2)]).is_ok(), "odd sides round chroma up");
    assert_eq!(ok(0, 3, vec![]).err(), Some(PictureError::Size { width: 0, height: 3 }));
    assert_eq!(ok(4, 2, vec![plane(4, 2)]).err(), Some(PictureError::Planes { want: 3, got: 1 }));
    let short = Plane { data: vec![0; 7], stride: 4 };
    assert_eq!(
        ok(4, 2, vec![short, plane(2, 1), plane(2, 1)]).err(),
        Some(PictureError::Short { plane: 0, len: 7, need: 8 })
    );
    let narrow = Plane { data: vec![0; 8], stride: 3 };
    assert_eq!(
        ok(4, 2, vec![narrow, plane(2, 1), plane(2, 1)]).err(),
        Some(PictureError::Stride { plane: 0, stride: 3, row_bytes: 4 })
    );
    let nv12 = Picture::new(4, 2, PixelFormat::Nv12, YuvColour::default(), vec![plane(4, 2), plane(2, 1)]);
    assert_eq!(
        nv12.err(),
        Some(PictureError::Stride { plane: 1, stride: 2, row_bytes: 4 }),
        "NV12's chroma is two bytes a texel"
    );
    let padded = Plane { data: vec![0; 2 * 8 - 4], stride: 8 };
    assert!(ok(4, 2, vec![padded, plane(2, 1), plane(2, 1)]).is_ok(), "the last row needs no padding");
}

#[test]
fn single_plane_formats_take_their_bytes_a_pixel() {
    let rgb = |stride, len| Picture::new(3, 2, PixelFormat::Rgb, YuvColour::default(), vec![Plane { data: vec![0; len], stride }]);
    assert!(rgb(9, 18).is_ok());
    assert_eq!(rgb(8, 18).err(), Some(PictureError::Stride { plane: 0, stride: 8, row_bytes: 9 }));
    assert_eq!(rgb(9, 17).err(), Some(PictureError::Short { plane: 0, len: 17, need: 18 }));
    let rgba = Picture::new(3, 2, PixelFormat::Rgba, YuvColour::default(), vec![Plane { data: vec![0; 24], stride: 12 }]);
    assert!(rgba.is_ok());
    let gray = Picture::new(3, 2, PixelFormat::Gray, YuvColour::default(), vec![plane(3, 2), plane(2, 1)]);
    assert_eq!(gray.err(), Some(PictureError::Planes { want: 1, got: 2 }));
    assert!(!PixelFormat::Gray.is_yuv(), "gray is not YUV");
    assert!(!PixelFormat::Rgba.is_yuv(), "RGBA is not YUV");
    assert!(PixelFormat::Nv12.is_yuv(), "NV12 is");
}
