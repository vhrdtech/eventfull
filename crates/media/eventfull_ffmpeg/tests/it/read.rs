//! The range reader over synthetic recordings: the frame at any tick by its stamped index, every frame of a range
//! and frames at a rate, scaled and converted frames, the sound of any range in phase with the tone, on the CPU and
//! on a VA-API GPU.

use std::f64::consts::PI;
use std::num::{NonZeroU16, NonZeroU32};
use std::path::Path;
use std::sync::Arc;

use eventfull_ffmpeg::synth::{self, Recording};
use eventfull_ffmpeg::{DecodeThreads, FfmpegError, Frame, SoundReader, VideoOptions, VideoReader, devices};
use eventfull_picture::{FrameRate, FrameShape, HwDecode, PixelFormat, Range, Step, VideoFrame, VideoRead};
use eventfull_sound::{SoundShape, SoundStream};
use eventfull_time::{Tick, TickSpan};
use exact_units::Millis;

const FPS: i64 = 30;
const SECOND: i64 = 1_000_000_000;

/// Six seconds at 30 fps, a keyframe a second, two B-frames between references, each frame stamped with its index.
fn stamped() -> Recording {
    Recording {
        width: synth::WIDTH,
        height: synth::HEIGHT,
        length: Millis::new(6_000),
        fps: 30,
        gop: 30,
        cuts: vec![Millis::new(2_500)],
        jump: None,
        audio: true,
        b_frames: 2,
        stamp: true,
        durations: Vec::new(),
    }
}

fn on(decode: HwDecode) -> VideoOptions {
    VideoOptions::only(decode)
}

fn span(from_ns: i64, to_ns: i64) -> TickSpan {
    TickSpan::new(Tick(from_ns), Tick(to_ns)).expect("ordered")
}

fn write(dir: &Path, rec: &Recording) -> std::path::PathBuf {
    let path = dir.join("recording.mp4");
    synth::write(&path, rec).expect("a synthetic recording");
    path
}

/// The index a frame of the stamped recording carries.
fn index(frame: &Frame<'_>) -> u32 {
    let luma = frame.plane(0).expect("a luma plane");
    synth::stamp(luma.data, luma.stride)
}

/// The frame index on screen at `t` ns.
fn index_at(t: i64) -> u32 {
    // frame i starts at floor(i / 30 s) in ns: the last start at or before t
    u32::try_from(((t + 1) * FPS - 1) / SECOND).expect("a short recording")
}

/// The frame at each of a set of ticks out of order, and every frame of a range, on the decoder of `decode`.
fn frame_exact(decode: HwDecode, format: PixelFormat) {
    let dir = tempfile::tempdir().expect("scratch");
    let path = write(dir.path(), &stamped());
    let mut reader = VideoReader::open(&path, on(decode)).expect("open");
    assert_eq!(reader.info().decode, decode);
    assert_eq!((reader.info().width, reader.info().height), (synth::WIDTH, synth::HEIGHT));
    // a keyframe, the frames on either side of one, inside a group, the first and the last, then backwards
    let ticks = [
        2 * SECOND,
        2 * SECOND - 1,
        SECOND + SECOND / 30,
        1_517_000_000,
        0,
        5_990_000_000,
        4_321_000_000,
        33_333_334,
    ];
    for t in ticks {
        let mut frames = reader.frames(TickSpan::instant(Tick(t)), FrameShape::Planes, Step::Every).expect("seek");
        let frame = frames.next_frame().expect("read").expect("a frame on screen");
        assert_eq!(index(&frame), index_at(t), "the frame at {t} ns");
        assert_eq!(frame.format, format);
        assert_eq!(frame.at, Tick(t));
        assert!(
            frame.start.0 <= t && t - frame.start.0 <= SECOND / FPS,
            "starts at {:?}, on screen at {t}",
            frame.start
        );
        assert!(frames.next_frame().expect("read").is_none(), "an instant has one frame");
    }

    let mut frames = reader.frames(span(SECOND, 2_500_000_000), FrameShape::Planes, Step::Every).expect("seek");
    let mut got = Vec::new();
    while let Some(frame) = frames.next_frame().expect("read") {
        got.push(index(&frame));
    }
    assert_eq!(got, (30..75).collect::<Vec<_>>(), "every frame of [1 s, 2.5 s), in order");
}

#[test]
fn the_frame_at_any_tick_is_the_one_on_screen() {
    frame_exact(HwDecode::Software, PixelFormat::I420);
}

/// The index a picture of the stamped recording carries.
fn picture_index(frame: &VideoFrame) -> u32 {
    let luma = frame.picture.planes().first().expect("a luma plane");
    synth::stamp(&luma.data, luma.stride as usize)
}

#[test]
fn a_keyframe_reads_alone_and_ticks_of_a_group_read_from_one_seek() {
    let dir = tempfile::tempdir().expect("scratch");
    let path = write(dir.path(), &stamped());
    let mut reader = VideoReader::open(&path, on(HwDecode::Software)).expect("open");
    // keyframes at 0, 1 s and 2 s, two B-frames held back after each; at 1.5 s, the keyframe before it
    for (t, want) in [(0, 0), (SECOND, 30), (2 * SECOND, 60), (1_500_000_000, 30)] {
        let f = reader.keyframe_at(Tick(t), FrameShape::Planes).expect("read").expect("a keyframe");
        assert_eq!((picture_index(&f), f.keyframe, f.at), (want, true, Tick(t)), "at {t} ns");
    }
    // ticks across two groups, one frame twice: each the frame on screen, the same frame the same picture
    let ticks = [SECOND + 1, 1_200_000_000, 1_200_000_001, 1_966_000_000, 2_400_000_000].map(Tick);
    let got = reader.frames_at(&ticks, FrameShape::Planes).expect("read");
    assert_eq!(got.len(), ticks.len());
    for (t, f) in ticks.iter().zip(&got) {
        let f = f.as_ref().expect("on screen");
        assert_eq!((picture_index(f), f.at), (index_at(t.0), *t), "the frame at {t:?}");
    }
    let picture = |i: usize| Arc::clone(&got.get(i).and_then(Option::as_ref).expect("on screen").picture);
    assert!(Arc::ptr_eq(&picture(1), &picture(2)), "one frame, one picture");
    let past = reader.frames_at(&[Tick(5_990_000_000), Tick(7 * SECOND)], FrameShape::Planes).expect("read");
    assert_eq!(past.iter().map(|f| f.as_ref().map(picture_index)).collect::<Vec<_>>(), [Some(179), None]);
    assert_eq!(reader.frames_at(&[], FrameShape::Planes).expect("read"), []);
}

/// MPEG-TS has no index: a read from its start rewinds to its first byte, where a seek by time lands after its first
/// IDR picture and decodes nothing until the next one.
#[test]
fn an_mpeg_ts_file_reads_from_its_first_frame() {
    let dir = tempfile::tempdir().expect("scratch");
    let path = dir.path().join("recording.ts");
    synth::write(&path, &stamped()).expect("a synthetic recording");
    let mut reader = VideoReader::open(&path, on(HwDecode::Software)).expect("open");
    let mut frames = reader.frames(span(0, SECOND), FrameShape::Planes, Step::Every).expect("seek");
    let mut got = Vec::new();
    while let Some(frame) = frames.next_frame().expect("read") {
        got.push(index(&frame));
    }
    // tick 0 is the sound's start, AAC's priming 21 ms before the first frame
    assert_eq!(got, (0..30).collect::<Vec<_>>(), "every frame of the first second");
    drop(frames);
    // a seek past the start whose first try lands after its tick steps back to the start
    let mut frames = reader.frames(TickSpan::instant(Tick(SECOND)), FrameShape::Planes, Step::Every).expect("seek");
    let frame = frames.next_frame().expect("read").expect("a frame on screen");
    assert_eq!(index(&frame), 29, "the frame on screen at 1 s");
}

#[test]
fn an_mpeg_ts_file_reads_its_last_frames() {
    let dir = tempfile::tempdir().expect("scratch");
    let path = dir.path().join("recording.ts");
    synth::write(&path, &stamped()).expect("a synthetic recording");
    let mut reader = VideoReader::open(&path, on(HwDecode::Software)).expect("open");
    // a seek after the last keyframe whose first try lands past it steps back to it
    for (t, want) in [(5_900_000_000, 176), (5_990_000_000, 179)] {
        let mut frames = reader.frames(TickSpan::instant(Tick(t)), FrameShape::Planes, Step::Every).expect("seek");
        let frame = frames.next_frame().expect("read").map(|f| index(&f));
        assert_eq!(frame, Some(want), "the frame on screen at {t} ns");
    }
}

#[test]
fn the_reader_names_the_codec() {
    let dir = tempfile::tempdir().unwrap();
    let path = write(dir.path(), &stamped());
    let reader = VideoReader::open(&path, on(HwDecode::Software)).unwrap();
    assert_eq!(reader.codec(), "h264");
}

#[test]
fn vaapi_reads_the_same_frames_as_software() {
    if !devices().contains(&HwDecode::Vaapi) {
        eprintln!("skipped: no Vaapi device on this PC");
        return;
    }
    frame_exact(HwDecode::Vaapi, PixelFormat::Nv12);
}

/// A reader whose device fails before its first frame reads on, on the fallback, and says so once.
///
/// The decode that fails on the M1's VA-API driver: a fresh decoder from a keyframe after the first, with B-frames.
/// Where the device decodes, or does not open, nothing falls back and the frames are the same.
#[test]
fn a_device_failing_before_its_first_frame_falls_back() {
    let dir = tempfile::tempdir().expect("scratch");
    let path = write(dir.path(), &stamped());
    let mut reader = VideoReader::open(
        &path,
        VideoOptions {
            device: HwDecode::Vaapi,
            fallback: HwDecode::Software,
            threads: DecodeThreads::ONE,
            ..VideoOptions::default()
        },
    )
    .expect("open");
    let fails = reader.info().decode == HwDecode::Vaapi && !devices().contains(&HwDecode::Vaapi);
    let opened = reader.info().decode;
    let mut frames = reader.frames(TickSpan::instant(Tick(2 * SECOND)), FrameShape::Planes, Step::Every).expect("seek");
    let frame = frames.next_frame().expect("read").expect("a frame on screen");
    assert_eq!(index(&frame), index_at(2 * SECOND));
    drop(frames);
    let fallback = reader.take_fallback();
    assert_eq!(fallback.map(|f| (f.from, f.to)), fails.then_some((HwDecode::Vaapi, HwDecode::Software)));
    assert_eq!(reader.take_fallback(), None, "reported once");
    assert_eq!(reader.info().decode, if fails { HwDecode::Software } else { opened });

    let mut frames = reader.frames(span(SECOND, 2_500_000_000), FrameShape::Planes, Step::Every).expect("seek");
    let mut got = Vec::new();
    while let Some(frame) = frames.next_frame().expect("read") {
        got.push(index(&frame));
    }
    assert_eq!(got, (30..75).collect::<Vec<_>>(), "every frame of [1 s, 2.5 s), in order");
}

#[test]
fn frames_at_a_rate_repeat_or_skip_source_frames() {
    let dir = tempfile::tempdir().expect("scratch");
    let path = write(dir.path(), &stamped());
    let mut reader = VideoReader::open(&path, on(HwDecode::Software)).expect("open");
    let rate = |num| {
        Step::Rate(FrameRate {
            num: NonZeroU32::new(num).expect("not zero"),
            den: NonZeroU32::MIN,
        })
    };

    let mut frames = reader.frames(span(0, 3 * SECOND), FrameShape::Planes, rate(10)).expect("seek");
    let mut got = Vec::new();
    while let Some(frame) = frames.next_frame().expect("read") {
        got.push((frame.at.0, index(&frame)));
    }
    let want: Vec<(i64, u32)> = (0..30).map(|i| (i * SECOND / 10, u32::try_from(i * 3).expect("small"))).collect();
    assert_eq!(got, want, "10 a second: every third frame");

    let mut frames = reader.frames(span(SECOND, SECOND + SECOND / 10), FrameShape::Planes, rate(60)).expect("seek");
    let mut got = Vec::new();
    while let Some(frame) = frames.next_frame().expect("read") {
        got.push(index(&frame));
    }
    assert_eq!(got, [30, 30, 31, 31, 32, 32], "60 a second: each frame twice");

    let mut frames = reader.frames(span(5_900_000_000, 9 * SECOND), FrameShape::Planes, rate(30)).expect("seek");
    let mut got = Vec::new();
    while let Some(frame) = frames.next_frame().expect("read") {
        got.push(index(&frame));
    }
    assert_eq!(got, [177, 178, 179], "no slots past the last frame");
}

#[test]
fn scaled_frames_are_converted_to_the_full_range() {
    let dir = tempfile::tempdir().expect("scratch");
    let rec = stamped();
    let path = write(dir.path(), &rec);
    let mut reader = VideoReader::open(&path, on(HwDecode::Software)).expect("open");
    let shape = |format| FrameShape::Scaled {
        width: NonZeroU32::new(64).expect("not zero"),
        height: NonZeroU32::new(36).expect("not zero"),
        format,
    };
    for (t, format, bytes) in [
        (SECOND, PixelFormat::Gray, 1),
        (3 * SECOND, PixelFormat::Rgb, 3),
        (4 * SECOND, PixelFormat::Rgba, 4),
    ] {
        let mut frames = reader.frames(TickSpan::instant(Tick(t)), shape(format), Step::Every).expect("seek");
        let frame = frames.next_frame().expect("read").expect("a frame");
        assert_eq!((frame.width, frame.height, frame.format), (64, 36, format));
        assert_eq!(frame.colour.range, Range::Limited, "the colour converted from: the recording's video range");
        let plane = frame.plane(0).expect("one plane");
        assert_eq!((plane.rows, plane.row_bytes), (36, 64 * bytes));
        let mid = plane.row(30).expect("a row below the stamp");
        let want = (i32::from(synth::level(&rec, Millis::new(t / 1_000_000))) - 16) * 255 / 219;
        for c in mid.get(32 * bytes..32 * bytes + bytes.min(3)).expect("a pixel") {
            assert!((i32::from(*c) - want).abs() <= 3, "{format:?} at {t}: {c}, the scene is {want}");
        }
        if format == PixelFormat::Rgba {
            assert_eq!(mid.get(32 * 4 + 3), Some(&255), "opaque");
        }
    }
    let mut frames = reader.frames(TickSpan::instant(Tick(SECOND)), shape(PixelFormat::I420), Step::Every).expect("seek");
    let frame = frames.next_frame().expect("read").expect("a frame");
    assert_eq!(frame.planes().len(), 3);
    assert_eq!((frame.plane(1).expect("u").rows, frame.plane(1).expect("u").row_bytes), (18, 32));
    drop(frames);
    let mut frames = reader.frames(TickSpan::instant(Tick(SECOND)), shape(PixelFormat::Nv12), Step::Every).expect("seek");
    let frame = frames.next_frame().expect("read").expect("a frame");
    assert_eq!(frame.planes().len(), 2);
    assert_eq!((frame.plane(1).expect("uv").rows, frame.plane(1).expect("uv").row_bytes), (18, 64));
}

/// The sound of `span` at `rate` on `channels`, read in small pieces.
fn sound(reader: &mut SoundReader, span: TickSpan, rate: u32, channels: u16) -> Vec<f32> {
    let shape = SoundShape {
        rate: NonZeroU32::new(rate).expect("not zero"),
        channels: NonZeroU16::new(channels).expect("not zero"),
    };
    let mut audio = reader.sound(span, shape).expect("seek");
    assert_eq!((audio.shape(), audio.start()), (shape, span.start()));
    let mut out = Vec::new();
    let mut buf = vec![0.0; 1_000 * usize::from(channels)];
    loop {
        let n = audio.read(&mut buf).expect("read");
        if n == 0 {
            return out;
        }
        out.extend_from_slice(buf.get(..n).expect("n is at most the buffer"));
    }
}

/// The phase in radians of the synthetic tone in `samples` (one channel, `rate` a second, from `start` ns) against
/// the tone the recording was written with, and its amplitude.
fn phase(samples: &[f32], rate: u32, start: i64) -> (f64, f64) {
    let (mut s, mut c) = (0.0, 0.0);
    for (k, v) in samples.iter().enumerate() {
        let t = start as f64 / SECOND as f64 + k as f64 / f64::from(rate);
        let w = 2.0 * PI * 440.0 * t;
        s += f64::from(*v) * w.sin();
        c += f64::from(*v) * w.cos();
    }
    let n = samples.len() as f64 / 2.0;
    (c.atan2(s), s.hypot(c) / n)
}

#[test]
fn the_sound_of_any_range_is_in_phase_with_the_tone() {
    let dir = tempfile::tempdir().expect("scratch");
    let path = write(dir.path(), &stamped());
    let mut reader = SoundReader::open(&path).expect("open");
    let one_sample = 2.0 * PI * 440.0 / 16_000.0;
    for start in [0, 1_234_567_891, 3 * SECOND, 5_500_000_000] {
        let mono = sound(&mut reader, span(start, start + SECOND / 2), 16_000, 1);
        assert_eq!(mono.len(), 8_000, "half a second at 16 kHz from {start}");
        let skip = if start == 0 { 1_600 } else { 0 };
        let (p, a) = phase(mono.get(skip..).expect("long enough"), 16_000, start + i64::from(skip as u32) * SECOND / 16_000);
        assert!(p.abs() < one_sample, "from {start}: {p} rad off, more than a sample");
        assert!(a > 0.1, "from {start}: amplitude {a}");
    }

    let whole = sound(&mut reader, span(2 * SECOND, 3 * SECOND), 48_000, 2);
    assert_eq!(whole.len(), 2 * 48_000, "two channels interleaved");
    let part = sound(&mut reader, span(2_500_000_000, 2_600_000_000), 48_000, 2);
    assert_eq!(part.len(), 2 * 4_800);
    let slice = whole.get(2 * 24_000..2 * 28_800).expect("inside");
    let worst = part.iter().zip(slice).map(|(a, b)| (a - b).abs()).fold(0.0_f32, f32::max);
    assert!(worst < 1e-3, "a range read alone matches the same range read inside a longer one: {worst}");
}

#[test]
fn silence_fills_a_jump_and_the_sound_ends_with_the_recording() {
    let dir = tempfile::tempdir().expect("scratch");
    let rec = Recording {
        jump: Some((Millis::new(2_000), Millis::new(4_000))),
        ..stamped()
    };
    let path = write(dir.path(), &rec);
    let mut reader = SoundReader::open(&path).expect("open");
    let mono = sound(&mut reader, span(SECOND, 5 * SECOND), 16_000, 1);
    assert_eq!(mono.len(), 4 * 16_000);
    let rms = |from_ms: usize, to_ms: usize| {
        let s = mono.get(from_ms * 16..to_ms * 16).expect("inside");
        (s.iter().map(|v| f64::from(*v).powi(2)).sum::<f64>() / s.len() as f64).sqrt()
    };
    assert!(rms(0, 900) > 0.05, "sound before the jump");
    assert_eq!(rms(1_100, 2_900), 0.0, "silence over the jump");
    assert!(rms(3_100, 4_000) > 0.05, "sound after it");
    let after = mono.get(3 * 16_000 + 1_600..).expect("inside");
    let (p, _) = phase(after, 16_000, 4 * SECOND + SECOND / 10);
    assert!(p.abs() < 2.0 * PI * 440.0 / 16_000.0, "in phase after the jump: {p}");

    let tail = sound(&mut reader, span(5_500_000_000, 9 * SECOND), 16_000, 1);
    assert!(tail.len().abs_diff(8_000) < 1_100, "the sound ends with the recording: {} samples", tail.len());

    let silent = write(dir.path(), &Recording { audio: false, ..stamped() });
    assert!(matches!(SoundReader::open(&silent), Err(FfmpegError::NoAudio { .. })));
}

#[test]
fn the_cpu_always_decodes() {
    assert!(devices().contains(&HwDecode::Software));
}
