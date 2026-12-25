//! Reads from a keyframe: spans joined write what one read of the whole file writes, frame for frame and sample for
//! sample, and an end moved while a read runs.

use std::num::{NonZeroU16, NonZeroU32};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use eventfull_ffmpeg::synth::{self, Recording, WriteOptions};
use eventfull_ffmpeg::{
    DecodedVideo, FfmpegError, FrameSink, ImageOptions, ImageWriter, Pick, Pump, PumpOptions, Pumped, RawSound, RawVideo, SpanEnd,
    VideoEncoder, VideoEncoderOptions, VideoOptions,
};
use eventfull_picture::{FrameShape, HwDecode, PixelFormat, Step};
use eventfull_sound::SoundShape;
use eventfull_time::{Tick, Ticks};
use exact_units::Millis;

use crate::outs::{Frames, Kept, Packets, Samples, rate, thumbs, video_options};

const SECOND: i64 = 1_000_000_000;

fn recording() -> Recording {
    Recording {
        width: synth::WIDTH,
        height: synth::HEIGHT,
        length: Millis::new(9_000),
        fps: 30,
        gop: 30,
        cuts: vec![Millis::new(2_500), Millis::new(6_100)],
        jump: None,
        audio: true,
        b_frames: 2,
        stamp: true,
        durations: Vec::new(),
    }
}

fn mono16k() -> SoundShape {
    SoundShape {
        rate: NonZeroU32::new(16_000).expect("a rate"),
        channels: NonZeroU16::new(1).expect("one"),
    }
}

/// Small frames at the source's every frame.
fn small() -> FrameShape {
    FrameShape::Scaled {
        width: NonZeroU32::new(32).expect("a width"),
        height: NonZeroU32::new(18).expect("a height"),
        format: PixelFormat::I420,
    }
}

/// An encoder at 2 frames a second, restarted every 4 s.
fn restarting() -> VideoEncoderOptions {
    VideoEncoderOptions { restart: Some(Ticks(4 * SECOND)), ..video_options() }
}

/// What a read writes: thumbnails at 10 a second, every frame small, the sound at 16 kHz, an encoder's packets, a
/// JPEG picture of each keyframe.
struct Outs {
    thumbs: RawVideo<Frames>,
    every: RawVideo<Frames>,
    sound: RawSound<Samples>,
    video: VideoEncoder<Packets>,
    pictures: ImageWriter<Packets>,
}

/// What a read wrote.
#[derive(Debug, Default, PartialEq)]
struct Written {
    thumbs: Vec<(u64, Tick)>,
    thumb_bytes: Vec<u8>,
    every: Vec<Tick>,
    every_bytes: Vec<u8>,
    first_sample: Option<u64>,
    samples: Vec<f32>,
    packets: Vec<Kept>,
    pictures: Vec<Kept>,
}

impl Outs {
    fn new() -> Self {
        Self {
            thumbs: RawVideo::new(thumbs(), Step::Rate(rate(10)), Frames::default()),
            every: RawVideo::new(small(), Step::Every, Frames::default()),
            sound: RawSound::new(mono16k(), Samples::new(1)),
            video: VideoEncoder::new(restarting(), Packets::default()).expect("an encoder"),
            pictures: ImageWriter::new(ImageOptions { pick: Pick::Keyframes, quality: 3 }, Packets::default()).expect("a JPEG writer"),
        }
    }

    fn written(self) -> Written {
        let (thumbs, every, sound) = (self.thumbs.into_out(), self.every.into_out(), self.sound.into_out());
        Written {
            thumbs: thumbs.frames,
            thumb_bytes: thumbs.bytes,
            every: every.frames.into_iter().map(|(_, t)| t).collect(),
            every_bytes: every.bytes,
            first_sample: sound.first,
            samples: sound.values,
            packets: self.video.into_out().packets,
            pictures: self.pictures.into_out().packets,
        }
    }
}

impl Written {
    /// `next` written after this.
    fn join(mut self, next: Self) -> Self {
        self.thumbs.extend(next.thumbs);
        self.thumb_bytes.extend(next.thumb_bytes);
        self.every.extend(next.every);
        self.every_bytes.extend(next.every_bytes);
        if let (Some(first), Some(after)) = (self.first_sample, next.first_sample) {
            assert_eq!(first + self.samples.len() as u64, after, "the next span's sound follows on");
        }
        self.first_sample = self.first_sample.or(next.first_sample);
        self.samples.extend(next.samples);
        self.packets.extend(next.packets);
        self.pictures.extend(next.pictures);
        self
    }

    /// What falls in the span from `from` to `end`: frames and slots by their start, samples by their time.
    fn cut(&self, from: i64, end: i64) -> Self {
        let frame = 64 * 36;
        let small = 32 * 18 * 3 / 2;
        let inside = |t: &Tick| (from..end).contains(&t.0);
        let first = |t: i64| u64::try_from((t * 16_000 + SECOND - 1) / SECOND).expect("after tick 0");
        let (a, b) = (first(from), first(end).min(self.samples.len() as u64));
        let range = |all: &[Tick], size: usize| {
            let lo = all.iter().position(inside).unwrap_or(all.len());
            let hi = all.iter().rposition(inside).map_or(lo, |i| i + 1);
            (lo, hi, size)
        };
        let thumb_ticks: Vec<_> = self.thumbs.iter().map(|(_, t)| *t).collect();
        let (tl, th, ts) = range(&thumb_ticks, frame);
        let (el, eh, es) = range(&self.every, small);
        Self {
            thumbs: self.thumbs.get(tl..th).expect("in range").to_vec(),
            thumb_bytes: self.thumb_bytes.get(tl * ts..th * ts).expect("in range").to_vec(),
            every: self.every.get(el..eh).expect("in range").to_vec(),
            every_bytes: self.every_bytes.get(el * es..eh * es).expect("in range").to_vec(),
            first_sample: Some(a),
            samples: self
                .samples
                .get(usize::try_from(a).expect("short")..usize::try_from(b).expect("short"))
                .expect("in range")
                .to_vec(),
            packets: Vec::new(),
            pictures: Vec::new(),
        }
    }
}

fn cpu() -> PumpOptions {
    PumpOptions { video: Some(VideoOptions::only(HwDecode::Software)), sound: true }
}

fn write(dir: &Path, name: &str, audio_rate: i32) -> PathBuf {
    let path = dir.join(name);
    synth::write_with(&path, &recording(), WriteOptions { audio_rate, ..WriteOptions::default() }).expect("a synthetic recording");
    path
}

/// One read of the whole file.
fn whole(path: &Path) -> (Written, Pumped) {
    let mut o = Outs::new();
    let pumped = Pump::open(path, cpu())
        .expect("open")
        .run(
            &mut [],
            &mut [&mut o.thumbs, &mut o.every, &mut o.sound, &mut o.video, &mut o.pictures],
            &AtomicBool::new(false),
        )
        .expect("one read");
    (o.written(), pumped)
}

/// A read of the span from `from` to `end`.
fn span(path: &Path, from: i64, end: i64) -> (Written, Pumped) {
    let mut o = Outs::new();
    let pumped = Pump::open(path, cpu())
        .expect("open")
        .run_from(
            Tick(from),
            &SpanEnd::new(Tick(end)),
            &mut [&mut o.thumbs, &mut o.every, &mut o.sound, &mut o.video, &mut o.pictures],
            &AtomicBool::new(false),
        )
        .expect("a read from a keyframe");
    (o.written(), pumped)
}

/// Spans from `starts` on, the last to the file's end, joined.
fn joined(path: &Path, starts: &[i64]) -> Written {
    let mut ends: Vec<i64> = starts.iter().skip(1).copied().collect();
    ends.push(20 * SECOND);
    let mut all = Written::default();
    for (from, end) in starts.iter().zip(&ends) {
        let (written, pumped) = span(path, *from, *end);
        let until = pumped.until.map(|t| t.0);
        assert!(until.is_none_or(|u| u == *end), "a span stops at its end: {until:?}");
        all = all.join(written);
    }
    all
}

/// The parts of `got` and `want` that differ, named.
fn check(got: &Written, want: &Written) {
    assert_eq!(got.thumbs, want.thumbs, "the same slots");
    assert!(got.thumb_bytes == want.thumb_bytes, "the same thumbnails");
    assert_eq!(got.every, want.every, "the same frames");
    assert!(got.every_bytes == want.every_bytes, "the same frames' pixels");
    assert_eq!(got.first_sample, want.first_sample, "the sound from the same sample");
    assert_eq!(got.samples.len(), want.samples.len(), "as many samples");
    let differ = got.samples.iter().zip(&want.samples).position(|(a, b)| a.to_bits() != b.to_bits());
    assert_eq!(differ, None, "the same samples");
    let starts = |w: &Written| w.packets.iter().map(|p| (p.0, p.1, p.2, p.3)).collect::<Vec<_>>();
    assert_eq!(starts(got), starts(want), "the same packets");
    assert!(got.packets == want.packets, "the same packets' bytes");
    let pictures = |w: &Written| w.pictures.iter().map(|p| (p.0, p.1, p.2, p.3)).collect::<Vec<_>>();
    assert_eq!(pictures(got), pictures(want), "the same pictures");
    assert!(got.pictures == want.pictures, "the same pictures' bytes");
}

#[test]
fn spans_joined_at_idr_pictures_write_what_one_read_writes() {
    let dir = tempfile::tempdir().expect("scratch");
    // MPEG-TS: every keyframe of the synthetic recording is an IDR picture, at each second
    let path = write(dir.path(), "recording.ts", 48_000);
    let (want, pumped) = whole(&path);
    assert_eq!(pumped.until, None);
    // the video starts after the sound's priming in MPEG-TS, and ends a frame later
    assert!((90..=91).contains(&want.thumbs.len()), "10 a second over 9 s: {}", want.thumbs.len());
    assert!((18..=19).contains(&want.packets.len()), "2 a second over 9 s: {}", want.packets.len());
    let got = joined(&path, &[0, 2 * SECOND, 5 * SECOND]);
    assert!(!want.pictures.is_empty(), "a picture of each keyframe");
    check(&got, &want);
}

#[test]
fn spans_joined_anywhere_write_what_one_read_writes() {
    let dir = tempfile::tempdir().expect("scratch");
    // MP4 at 44.1 kHz, units with length prefixes; none of these starts lands on a keyframe
    let path = write(dir.path(), "recording.mp4", 44_100);
    let (want, _) = whole(&path);
    let got = joined(&path, &[0, 3_216_000_000, 6_050_000_000]);
    assert!(!want.pictures.is_empty(), "a picture of each keyframe");
    check(&got, &want);
}

#[test]
fn a_span_from_a_middle_idr_picture_writes_what_one_read_writes() {
    let dir = tempfile::tempdir().expect("scratch");
    // closed GOP by default: frame 90 (3 s, 30 fps) is a real IDR picture, not an open-GOP recovery point
    let path = write(dir.path(), "recording.mp4", 44_100);
    let (want, _) = whole(&path);
    let got = joined(&path, &[0, 3 * SECOND]);
    check(&got, &want);
}

/// A sink that moves the end of its read once a frame starts at `at`.
struct Mover {
    end: Arc<SpanEnd>,
    at: i64,
    to: i64,
}

impl FrameSink for Mover {
    fn video(&mut self, frame: &DecodedVideo<'_>) -> Result<(), FfmpegError> {
        if frame.start().0 >= self.at {
            self.end.set(Tick(self.to));
        }
        Ok(())
    }

    fn finish(&mut self, _pumped: &Pumped) -> Result<(), FfmpegError> {
        Ok(())
    }
}

#[test]
fn an_end_moved_while_a_read_runs_stops_it_there() {
    let dir = tempfile::tempdir().expect("scratch");
    let path = write(dir.path(), "recording.ts", 48_000);
    let (want, _) = whole(&path);
    let read = |to: i64| {
        let end = Arc::new(SpanEnd::new(Tick(20 * SECOND)));
        let mut mover = Mover { end: Arc::clone(&end), at: 3 * SECOND, to };
        let mut o = Outs::new();
        let pumped = Pump::open(&path, cpu())
            .expect("open")
            .run_from(
                Tick(2 * SECOND),
                &end,
                &mut [&mut mover, &mut o.thumbs, &mut o.every, &mut o.sound],
                &AtomicBool::new(false),
            )
            .expect("a read from a keyframe");
        (o.written(), pumped)
    };

    let (got, pumped) = read(4 * SECOND);
    assert_eq!(pumped.until, Some(Tick(4 * SECOND)), "stopped at the moved end");
    check(&got, &want.cut(2 * SECOND, 4 * SECOND));

    // moved behind what was given already: the end is where the given frames and sound end
    let (got, pumped) = read(2_500_000_000);
    let until = pumped.until.expect("stopped before the file's end").0;
    assert!((3 * SECOND..4 * SECOND).contains(&until), "the end of what was given: {until}");
    check(&got, &want.cut(2 * SECOND, until));
}
