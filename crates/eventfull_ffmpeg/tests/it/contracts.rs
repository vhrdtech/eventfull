//! The readers through `VideoRead` and `SoundRead`, the probe and the runtime: what a player or a detector sees.

use std::num::{NonZeroU16, NonZeroU32};
use std::sync::Arc;

use eventfull_ffmpeg::synth::{self, Recording};
use eventfull_ffmpeg::{SoundReader, VideoOptions, VideoReader, probe, runtime};
use eventfull_picture::{FrameRate, FrameShape, HwDecode, Matrix, PixelFormat, Range, Step, VideoRead};
use eventfull_sound::{SoundRead, SoundShape};
use eventfull_time::{Tick, TickSpan};
use exact_units::Millis;

const SECOND: i64 = 1_000_000_000;

fn recording(audio: bool) -> Recording {
    Recording {
        width: synth::WIDTH,
        height: synth::HEIGHT,
        length: Millis::new(3_000),
        fps: 30,
        gop: 30,
        cuts: vec![Millis::new(1_500)],
        jump: None,
        audio,
        b_frames: 2,
        stamp: true,
        durations: Vec::new(),
    }
}

#[test]
fn the_probe_names_the_streams_without_decoding() {
    let dir = tempfile::tempdir().expect("scratch");
    let path = dir.path().join("recording.mp4");
    synth::write(&path, &recording(true)).expect("a synthetic recording");
    let info = probe(&path).expect("probe");
    let video = info.video.expect("a video stream");
    assert_eq!((video.width, video.height, video.decode), (synth::WIDTH, synth::HEIGHT, HwDecode::Software));
    let thirty = FrameRate {
        num: NonZeroU32::new(30).expect("not zero"),
        den: NonZeroU32::MIN,
    };
    assert_eq!(video.frame_rate, Some(thirty));
    let audio = info.audio.expect("an audio stream");
    assert_eq!((audio.rate.get(), audio.channels.get()), (48_000, 2));
    let length = info.length.expect("mp4 says its length");
    assert!((3 * SECOND..3 * SECOND + SECOND / 10).contains(&length.0), "{length:?}");

    let silent = dir.path().join("silent.mp4");
    synth::write(&silent, &recording(false)).expect("a synthetic recording");
    assert_eq!(probe(&silent).expect("probe").audio, None);
    assert!(runtime().starts_with("libavcodec "), "{}", runtime());
}

#[test]
fn video_read_gives_pictures_one_arc_per_frame() {
    let dir = tempfile::tempdir().expect("scratch");
    let path = dir.path().join("recording.mp4");
    synth::write(&path, &recording(false)).expect("a synthetic recording");
    let mut reader = VideoReader::open(&path, VideoOptions::default()).expect("open");
    assert_eq!(VideoRead::info(&reader).length.map(|l| l.0 / 100_000_000), Some(30));

    let frame = reader.frame_at(Tick(SECOND), FrameShape::Planes).expect("read").expect("a frame on screen");
    assert_eq!((frame.start, frame.at), (Tick(SECOND), Tick(SECOND)));
    assert!(frame.keyframe, "frame 30 starts a group of 30");
    let picture = &frame.picture;
    assert_eq!(
        (picture.width(), picture.height(), picture.format()),
        (synth::WIDTH, synth::HEIGHT, PixelFormat::I420)
    );
    assert_eq!(picture.colour().matrix, Matrix::Bt601, "under 720 rows and unmarked: BT.601");
    assert_eq!(picture.colour().range, Range::Limited);
    let luma = picture.planes().first().expect("a luma plane");
    assert_eq!(synth::stamp(&luma.data, luma.stride as usize), 30);
    assert!(reader.frame_at(Tick(-1), FrameShape::Planes).expect("read").is_none(), "nothing before frame 0");

    let sixty = FrameRate {
        num: NonZeroU32::new(60).expect("not zero"),
        den: NonZeroU32::MIN,
    };
    let span = TickSpan::new(Tick(SECOND), Tick(SECOND + SECOND / 10)).expect("ordered");
    let frames: Vec<_> = VideoRead::frames(&mut reader, span, FrameShape::Planes, Step::Rate(sixty))
        .expect("seek")
        .collect::<Result<_, _>>()
        .expect("read");
    assert_eq!(frames.len(), 6);
    for pair in frames.chunks(2) {
        let [a, b] = pair else { panic!("pairs") };
        assert!(Arc::ptr_eq(&a.picture, &b.picture), "a frame shown twice is one picture");
        assert_eq!(a.start, b.start);
    }
    let [first, _, third, ..] = frames.as_slice() else {
        panic!("six frames")
    };
    assert!(!Arc::ptr_eq(&first.picture, &third.picture), "the next frame is another picture");
    let keys: Vec<bool> = frames.iter().map(|f| f.keyframe).collect();
    assert_eq!(keys, [true, true, false, false, false, false]);
}

#[test]
fn sound_read_gives_samples_by_index_at_the_streams_rate() {
    let dir = tempfile::tempdir().expect("scratch");
    let path = dir.path().join("recording.mp4");
    synth::write(&path, &recording(true)).expect("a synthetic recording");
    let mut reader = SoundReader::open(&path).expect("open");
    let shape = SoundRead::info(&reader).shape();
    assert_eq!(
        shape,
        SoundShape {
            rate: NonZeroU32::new(48_000).expect("not zero"),
            channels: NonZeroU16::new(2).expect("not zero")
        }
    );
    let sound = reader.samples(48_000, 4_800).expect("read").expect("a range on the clock");
    assert_eq!((sound.start(), sound.len()), (Tick(SECOND), 4_800));
    let peak = sound.values().iter().fold(0.0_f32, |m, v| m.max(v.abs()));
    assert!((0.15..0.25).contains(&peak), "the tone's 0.2: {peak}");
    let past = reader.samples(10 * 48_000, 100).expect("read").expect("a range on the clock");
    assert!(past.values().iter().all(|v| *v == 0.0), "silence past the end");
}
