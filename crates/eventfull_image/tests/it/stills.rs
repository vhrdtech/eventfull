//! A still or a folder of stills as a VideoRead.

use std::num::NonZeroU32;
use std::sync::Arc;

use eventfull_image::{Stills, StillsError, encode_jpeg};
use eventfull_picture::{FrameRate, FrameShape, PixelFormat, Step, TICKS_PER_SECOND, VideoRead};
use eventfull_time::{Tick, TickSpan, Ticks};

use crate::{png, px, rgb};

const S: i64 = TICKS_PER_SECOND;

/// A folder of three 8 x 4 stills, red, green and blue: a PNG, a JPEG and a PNG, named in that order, beside a text file.
fn folder() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("a temp dir");
    let solid = |c: [u8; 3]| rgb(8, 4, move |_, _| c);
    std::fs::write(dir.path().join("a.png"), png(&solid([255, 0, 0]))).expect("write");
    std::fs::write(dir.path().join("b.JPG"), encode_jpeg(&solid([0, 255, 0]), 100).expect("jpeg")).expect("write");
    std::fs::write(dir.path().join("c.png"), png(&solid([0, 0, 255]))).expect("write");
    std::fs::write(dir.path().join("notes.txt"), "not a still").expect("write");
    dir
}

fn colour(f: &eventfull_picture::VideoFrame) -> Vec<u8> {
    px(&f.picture, 4, 2)
}

fn near(a: &[u8], b: [u8; 3]) -> bool {
    a.iter().zip(b).all(|(x, y)| x.abs_diff(y) <= 4)
}

#[test]
fn a_folder_is_a_video_of_its_stills_in_name_order() {
    let dir = folder();
    let mut v = Stills::open(dir.path(), Ticks(S)).expect("opens");
    assert_eq!(v.len(), 3, "the text file is skipped");
    let info = *v.info();
    assert_eq!((info.width, info.height, info.length), (8, 4, Some(Ticks(3 * S))));
    let span = TickSpan::new(Tick(0), Tick(3 * S)).expect("ordered");
    let frames: Vec<_> = v.frames(span, FrameShape::Planes, Step::Every).expect("reads").map(|f| f.expect("frame")).collect();
    assert_eq!(frames.iter().map(|f| f.start).collect::<Vec<_>>(), [Tick(0), Tick(S), Tick(2 * S)]);
    assert!(frames.iter().all(|f| f.keyframe));
    assert_eq!(colour(&frames[0]), [255, 0, 0]);
    assert!(near(&colour(&frames[1]), [0, 255, 0]), "the JPEG: {:?}", colour(&frames[1]));
    assert_eq!(colour(&frames[2]), [0, 0, 255]);
}

#[test]
fn frame_at_is_the_still_on_screen_and_none_outside() {
    let dir = folder();
    let mut v = Stills::open(dir.path(), Ticks(S)).expect("opens");
    let f = v.frame_at(Tick(S + S / 2), FrameShape::Planes).expect("reads").expect("a frame");
    assert_eq!((f.start, f.at), (Tick(S), Tick(S + S / 2)));
    assert!(v.frame_at(Tick(-1), FrameShape::Planes).expect("reads").is_none());
    assert!(v.frame_at(Tick(3 * S), FrameShape::Planes).expect("reads").is_none(), "past the last still");
    // a span starting mid-still gives that still first, then the next that starts inside
    let span = TickSpan::new(Tick(S / 2), Tick(S + 1)).expect("ordered");
    let n = v.frames(span, FrameShape::Planes, Step::Every).expect("reads").count();
    assert_eq!(n, 2);
}

#[test]
fn a_rate_repeats_a_still_and_the_same_still_is_the_same_arc() {
    let dir = folder();
    let mut v = Stills::open(dir.path(), Ticks(S)).expect("opens");
    let four = FrameRate {
        num: NonZeroU32::new(4).expect("not 0"),
        den: NonZeroU32::new(1).expect("not 0"),
    };
    let span = TickSpan::new(Tick(0), Tick(S)).expect("ordered");
    let frames: Vec<_> = v
        .frames(span, FrameShape::Planes, Step::Rate(four))
        .expect("reads")
        .map(|f| f.expect("frame"))
        .collect();
    assert_eq!(frames.len(), 4);
    assert!(frames.windows(2).all(|w| Arc::ptr_eq(&w[0].picture, &w[1].picture)), "one still, one Arc");
    let again = v.frame_at(Tick(0), FrameShape::Planes).expect("reads").expect("a frame");
    assert!(Arc::ptr_eq(&again.picture, &frames[0].picture), "kept decoded");
}

#[test]
fn a_scaled_shape_resizes_and_converts() {
    let dir = folder();
    let mut v = Stills::open(dir.path(), Ticks(S)).expect("opens");
    let dim = |n| NonZeroU32::new(n).expect("not 0");
    let shape = |format| FrameShape::Scaled { width: dim(4), height: dim(2), format };
    let f = v.frame_at(Tick(0), shape(PixelFormat::Rgba)).expect("reads").expect("a frame");
    assert_eq!((f.picture.width(), f.picture.height(), f.picture.format()), (4, 2, PixelFormat::Rgba));
    assert_eq!(px(&f.picture, 1, 1), [255, 0, 0, 255]);
    let g = v.frame_at(Tick(S), shape(PixelFormat::Gray)).expect("reads").expect("a frame");
    assert_eq!(g.picture.format(), PixelFormat::Gray);
    assert!(px(&g.picture, 0, 0)[0].abs_diff(150) <= 4, "green's BT.601 luma: {:?}", px(&g.picture, 0, 0));
    for format in [PixelFormat::I420, PixelFormat::Nv12] {
        let f = v.frame_at(Tick(0), shape(format)).expect("reads").expect("a frame");
        assert_eq!(f.picture.planes().len(), format.planes());
        // red in BT.709 limited: Y 63, Cb 102, Cr 240
        assert!(px(&f.picture, 1, 1)[0].abs_diff(63) <= 2, "{format:?} luma {:?}", px(&f.picture, 1, 1));
    }
    let a = v.frame_at(Tick(0), shape(PixelFormat::Rgb)).expect("reads").expect("a frame");
    let b = v.frame_at(Tick(0), shape(PixelFormat::Rgb)).expect("reads").expect("a frame");
    assert!(Arc::ptr_eq(&a.picture, &b.picture), "a repeated read of one shape hands one picture");
}

#[test]
fn a_single_file_is_one_frame_and_bad_input_is_refused() {
    let dir = folder();
    let mut v = Stills::open(dir.path().join("a.png"), Ticks(2 * S)).expect("opens");
    assert_eq!((v.len(), v.info().length), (1, Some(Ticks(2 * S))));
    assert!(v.frame_at(Tick(S), FrameShape::Planes).expect("reads").is_some());
    assert!(matches!(Stills::open(dir.path().join("a.png"), Ticks(0)), Err(StillsError::Hold(_))));
    assert!(matches!(Stills::open(dir.path().join("missing.png"), Ticks(S)), Err(StillsError::Io { .. })));
    assert!(matches!(Stills::open(dir.path().join("notes.txt"), Ticks(S)), Err(StillsError::Still { .. })));
    let empty = tempfile::tempdir().expect("a temp dir");
    assert!(matches!(Stills::open(empty.path(), Ticks(S)), Err(StillsError::Empty(_))));
}

#[test]
fn a_still_that_goes_bad_after_opening_fails_its_frame_only() {
    let dir = folder();
    let mut v = Stills::open(dir.path(), Ticks(S)).expect("opens");
    std::fs::write(dir.path().join("c.png"), b"broken").expect("write");
    let span = TickSpan::new(Tick(0), Tick(3 * S)).expect("ordered");
    let got: Vec<_> = v.frames(span, FrameShape::Planes, Step::Every).expect("reads").collect();
    assert_eq!(got.len(), 3);
    assert!(got[0].is_ok() && got[1].is_ok() && got[2].is_err());
}
