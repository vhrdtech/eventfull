//! A reader on a grid (TL-189): a 12 fps stream with a reference frame every sixth frame, the frames between
//! B-frames that nothing refers to, reads as 2 fps, on the grid's frames only.

use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use eventfull_ffmpeg::synth::{self, Recording};
use eventfull_ffmpeg::{EncodeSize, Frame, FrameSet, Pump, PumpOptions, VideoEncoder, VideoEncoderOptions, VideoOptions, VideoReader};
use eventfull_picture::{FrameRate, FrameShape, HwDecode, Step};
use eventfull_time::{Tick, TickSpan, Ticks};
use exact_units::Millis;

const SECOND: i64 = 1_000_000_000;

/// Six seconds at 30 fps, each frame stamped with its index.
fn stamped() -> Recording {
    Recording {
        width: synth::WIDTH,
        height: synth::HEIGHT,
        length: Millis::new(6_000),
        fps: 30,
        gop: 30,
        cuts: Vec::new(),
        jump: None,
        audio: false,
        b_frames: 0,
        stamp: true,
        durations: Vec::new(),
    }
}

fn rate(num: u32) -> FrameRate {
    FrameRate {
        num: NonZeroU32::new(num).expect("not zero"),
        den: NonZeroU32::MIN,
    }
}

/// The recording re-encoded at 12 fps, a keyframe every 2 s from a fresh encoder, five B-frames that nothing refers
/// to between reference frames: x264 with fixed B-frames and no pyramid.
fn twelve_fps(dir: &Path) -> PathBuf {
    twelve_fps_from(dir, "mp4")
}

/// [`twelve_fps`] of the recording written in the container `extension` names.
fn twelve_fps_from(dir: &Path, extension: &str) -> PathBuf {
    let source = dir.join("recording").with_extension(extension);
    synth::write(&source, &stamped()).expect("a synthetic recording");
    let out = dir.join("proxy.mkv");
    let options = |k: &str, v: &str| (k.to_owned(), v.to_owned());
    let mut video = VideoEncoder::create(
        &out,
        VideoEncoderOptions {
            encoder: "libx264".to_owned(),
            options: vec![
                options("crf", "18"),
                options("preset", "veryfast"),
                options("threads", "1"),
                options("x264-params", "bframes=5:b-adapt=0:b-pyramid=none:scenecut=0:min-keyint=24"),
            ],
            size: EncodeSize::Source,
            step: Step::Rate(rate(12)),
            gop: NonZeroU32::new(24),
            restart: Some(Ticks(2 * SECOND)),
        },
    )
    .expect("an encoder");
    let pump = Pump::open(
        &source,
        PumpOptions {
            video: Some(VideoOptions::only(HwDecode::Software)),
            sound: false,
        },
    )
    .expect("open");
    pump.run(&mut [], &mut [&mut video], &AtomicBool::new(false)).expect("encode");
    out
}

/// The index a frame carries: the source frame on screen at its start.
fn index(frame: &Frame<'_>) -> u32 {
    let luma = frame.plane(0).expect("a luma plane");
    synth::stamp(luma.data, luma.stride)
}

/// Every frame of `span` as (start in ms, stamped index).
fn every(reader: &mut VideoReader, span: TickSpan) -> Vec<(i64, u32)> {
    let mut frames = reader.frames(span, FrameShape::Planes, Step::Every).expect("seek");
    let mut got = Vec::new();
    while let Some(frame) = frames.next_frame().expect("read") {
        got.push((frame.start.0 / 1_000_000, index(&frame)));
    }
    got
}

fn whole() -> TickSpan {
    TickSpan::new(Tick(0), Tick(6 * SECOND)).expect("ordered")
}

#[test]
fn a_grid_gives_only_the_frames_on_its_slots() {
    let dir = tempfile::tempdir().expect("scratch");
    let path = twelve_fps(dir.path());
    let mut reader = VideoReader::open(&path, VideoOptions::only(HwDecode::Software)).expect("open");
    assert_eq!(reader.frame_set(), FrameSet::Every);
    assert_eq!(every(&mut reader, whole()).len(), 72, "12 fps for 6 s");

    // the half seconds: source frame 15 k at k / 2 s
    let want: Vec<(i64, u32)> = (0..12).map(|k| (k * 500, u32::try_from(k * 15).expect("small"))).collect();
    for references_only in [false, true] {
        reader.set_frames(FrameSet::Grid { rate: rate(2), references_only });
        assert_eq!(every(&mut reader, whole()), want, "references only: {references_only}");
    }
}

#[test]
fn the_reference_before_a_keyframe_is_never_on_screen() {
    let dir = tempfile::tempdir().expect("scratch");
    let path = twelve_fps(dir.path());
    let mut reader = VideoReader::open(&path, VideoOptions::only(HwDecode::Software)).expect("open");
    reader.set_frames(FrameSet::Grid { rate: rate(2), references_only: true });
    // x264 closes each group with a P-frame at 23/12 s; the grid's frame at 1.5 s stays on screen to 2 s
    for t in [1_500_000_000, 1_917_000_000, 1_999_999_999] {
        let mut frames = reader.frames(TickSpan::instant(Tick(t)), FrameShape::Planes, Step::Every).expect("seek");
        let frame = frames.next_frame().expect("read").expect("a frame on screen");
        assert_eq!((frame.start.0, index(&frame)), (1_500_000_000, 45), "the frame at {t} ns");
    }
    // three a second: slots off the grid take the grid's frame before them
    let mut frames = reader
        .frames(
            TickSpan::new(Tick(SECOND), Tick(2 * SECOND)).expect("ordered"),
            FrameShape::Planes,
            Step::Rate(rate(3)),
        )
        .expect("seek");
    let mut got = Vec::new();
    while let Some(frame) = frames.next_frame().expect("read") {
        got.push(index(&frame));
    }
    assert_eq!(got, [30, 30, 45], "slots at 1, 1.33 and 1.67 s");
    // the last grid frame stays on screen to the next slot, past its own 1/12 s
    let mut frames = reader
        .frames(TickSpan::instant(Tick(5_900_000_000)), FrameShape::Planes, Step::Every)
        .expect("seek");
    let frame = frames.next_frame().expect("read").expect("a frame on screen");
    assert_eq!(index(&frame), 165);
}

#[test]
fn a_slot_between_a_frame_s_end_and_the_next_start_shows_that_frame() {
    // Matroska keeps whole milliseconds: a 30 fps frame lasts 33 ms, and the next starts at 34 ms at times. The 12 fps
    // slot at 166.67 ms falls after frame 4's 133 to 166 ms and before frame 5's 167 ms: frame 4 is still on screen.
    let dir = tempfile::tempdir().expect("scratch");
    let path = twelve_fps_from(dir.path(), "mkv");
    let mut proxy = VideoReader::open(&path, VideoOptions::only(HwDecode::Software)).expect("open");
    let encoded: Vec<u32> = every(&mut proxy, whole()).into_iter().map(|(_, i)| i).collect();
    let mut source = VideoReader::open(&dir.path().join("recording.mkv"), VideoOptions::only(HwDecode::Software)).expect("open");
    let mut frames = source.frames(whole(), FrameShape::Planes, Step::Rate(rate(12))).expect("seek");
    let mut on_screen = Vec::new();
    while let Some(frame) = frames.next_frame().expect("read") {
        on_screen.push(index(&frame));
    }
    assert_eq!(encoded, on_screen, "the encoder's slots show what a reader at 12 fps shows");
}
