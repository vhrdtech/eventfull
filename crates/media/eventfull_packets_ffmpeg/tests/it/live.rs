//! A stream that comes in segments, kept in memory for its last part ([LiveTape]): one timeline over a clock that goes on,
//! jumps, wraps or sends again, and readers that go on as the oldest part is dropped.

use std::io::Cursor;
use std::sync::atomic::AtomicBool;

use eventfull_ffmpeg::synth::{self, Recording, WriteOptions};
use eventfull_ffmpeg::{MediaSource, SoundReader, VideoOptions, VideoReader};
use eventfull_packets::{Arrived, LiveOptions};
use eventfull_packets_ffmpeg::{LiveReader, LiveTape};
use eventfull_picture::{FrameShape, HwDecode, Step, VideoFrame};
use eventfull_time::{Tick, TickSpan, Ticks};
use exact_units::{Bytes, Millis};

use crate::common::{self, MEDIA};

const S: i64 = 1_000_000_000;
/// Frames of a segment of [LENGTH].
const FRAMES: u64 = 50;
const LENGTH: Millis<i64> = Millis::new(2_000);
/// After how many milliseconds a transport stream's timestamps wrap.
const WRAP: i64 = (1 << 33) / 90;

/// Two seconds of a transport stream at 25 pictures a second, a keyframe a second, whose clock is at `start`.
fn segment(start: i64) -> Vec<u8> {
    let dir = tempfile::tempdir().expect("a scratch folder");
    let path = dir.path().join("segment.ts");
    let rec = Recording {
        length: LENGTH,
        fps: 25,
        gop: 25,
        cuts: Vec::new(),
        ..common::recording()
    };
    synth::write_with(&path, &rec, WriteOptions { start: Millis::new(start), ..WriteOptions::default() }).expect("a segment");
    std::fs::read(&path).expect("its bytes")
}

fn tape(options: LiveOptions) -> LiveTape {
    LiveTape::new(&common::run_record(1), MEDIA, options).expect("a tape")
}

fn push(tape: &mut LiveTape, bytes: &[u8], at: Option<Tick>) -> Arrived {
    let source = MediaSource::Stream(Box::new(Cursor::new(bytes.to_vec())));
    tape.segment(source, at, &AtomicBool::new(false)).expect("a segment")
}

fn video(reader: &LiveReader) -> VideoReader {
    let source = reader.video().expect("read").expect("video");
    VideoReader::open_source(source, VideoOptions::only(HwDecode::Software)).expect("its video")
}

fn stamp(f: &VideoFrame) -> u64 {
    let luma = &f.picture.planes()[0];
    u64::from(synth::stamp(&luma.data, luma.stride as usize))
}

/// Every picture of the finished tape `t`, in order: each is the frame its place in the index names, none missing, none twice.
fn assert_whole(mut t: LiveTape, frames: core::ops::Range<u64>, what: &str) {
    // the last pictures that decode out of order are placed once no more come
    t.finish().expect("finished");
    let reader = t.reader();
    let index = reader.frames();
    assert_eq!((index.first(), index.len()), (frames.start, frames.end), "{what}: the frames held");
    let span = reader.reach().expect("held").span;
    let mut video = video(&reader);
    let shown: Vec<VideoFrame> = video
        .frames(span, FrameShape::Planes, Step::Every)
        .expect("read")
        .pictures()
        .map(|f| f.expect("decoded"))
        .collect();
    assert_eq!(shown.len() as u64, frames.end - frames.start, "{what}: pictures decoded");
    for (f, n) in shown.iter().zip(frames) {
        assert_eq!(index.ordinal_at(f.start), Some(n), "{what}: the picture at {:?}", f.start);
        assert_eq!(stamp(f), n % FRAMES, "{what}: picture {n}");
    }
}

/// The pictures of `ordinals` follow each other at 25 a second.
fn assert_even(reader: &LiveReader, ordinals: core::ops::Range<u64>, what: &str) {
    let index = reader.frames();
    for n in ordinals {
        let span = index.frame(n).expect("held").span;
        let lasts = span.end().0 - span.start().0;
        assert!((lasts - S / 25).abs() <= 1_000, "{what}: picture {n} lasts {lasts} ns");
    }
}

#[test]
fn segments_of_one_clock_are_one_stream() {
    let mut t = tape(LiveOptions::default());
    let reader = t.reader();
    assert_eq!(reader.reach(), None, "nothing came");
    assert!(reader.video().expect("asked").is_none());
    for n in 0..3 {
        push(&mut t, &segment(100_000 + n * 2_000), None);
    }
    let reach = reader.reach().expect("held");
    assert!(reach.live);
    assert!((reach.span.end().0 - 6 * S).abs() < S / 10, "{reach:?}");
    assert_whole(t, 0..3 * FRAMES, "three segments");
    assert_even(&reader, 0..3 * FRAMES - 1, "three segments");
    assert!(!reader.reach().expect("still held").live);
}

#[test]
fn a_clock_that_jumps_or_wraps_goes_on_after_what_is_held() {
    for (what, starts) in [
        ("a jump back", [500_000, 502_000, 3_000, 5_000]),
        ("a jump on", [500_000, 502_000, 90_000_000, 90_002_000]),
        // the muxer puts its timestamps 1.4 s on
        ("a wrap", [WRAP - 5_400, WRAP - 3_400, WRAP - 1_400, WRAP + 600]),
        ("a wrap inside a segment", [WRAP - 4_400, WRAP - 2_400, WRAP - 400, WRAP + 1_600]),
    ] {
        let mut t = tape(LiveOptions::default());
        for start in starts {
            push(&mut t, &segment(start), None);
        }
        let reader = t.reader();
        assert_whole(t, 0..4 * FRAMES, what);
        let end = reader.reach().expect("held").span.end();
        assert!((end.0 - 8 * S).abs() < S / 5, "{what}: 8 s are held as {end:?}");
        if what.starts_with("a wrap") {
            assert_even(&reader, 0..4 * FRAMES - 1, what);
        }
    }
}

#[test]
fn a_segment_sent_again_changes_nothing() {
    let mut t = tape(LiveOptions::default());
    let segments: Vec<Vec<u8>> = (0..3).map(|n| segment(100_000 + n * 2_000)).collect();
    let mut at = Vec::new();
    for s in &segments {
        at.push(push(&mut t, s, None).at);
    }
    let reach = t.reader().reach();
    let again = push(&mut t, &segments[1], at[1]);
    assert_eq!((again.packets, again.at), (0, at[1]), "{again:?}");
    assert_eq!(t.reader().reach(), reach);
    assert_whole(t, 0..3 * FRAMES, "sent again");
}

#[test]
fn a_short_hole_stays_and_a_long_one_closes() {
    let mut t = tape(LiveOptions::default());
    push(&mut t, &segment(100_000), None);
    push(&mut t, &segment(103_000), None);
    let end = |t: &LiveTape| t.reader().reach().expect("held").span.end().0;
    assert!((end(&t) - 5 * S).abs() < S / 5, "one second is missing: {}", end(&t));
    push(&mut t, &segment(135_000), None);
    assert!((end(&t) - 7 * S).abs() < S / 5, "thirty seconds were closed: {}", end(&t));
    assert_whole(t, 0..3 * FRAMES, "holes");
}

#[test]
fn a_segment_that_is_none_is_refused_and_the_next_goes_on() {
    let mut t = tape(LiveOptions::default());
    push(&mut t, &segment(100_000), None);
    let source = MediaSource::Stream(Box::new(Cursor::new(vec![0x5a; 40_000])));
    assert!(t.segment(source, None, &AtomicBool::new(false)).is_err(), "no container");
    push(&mut t, &segment(102_000), None);
    assert_whole(t, 0..2 * FRAMES, "after a bad segment");
}

/// Only the last part is held; a reader that stood in what was dropped goes on with the first keyframe held.
#[test]
fn the_oldest_part_goes_and_a_reader_in_it_goes_on() {
    let mut t = tape(LiveOptions {
        kept: Ticks(6 * S),
        bytes_max: Bytes::new(8 << 20),
        ..LiveOptions::default()
    });
    let reader = t.reader();
    push(&mut t, &segment(100_000), None);
    push(&mut t, &segment(102_000), None);
    let mut video = video(&reader);
    let mut sound = SoundReader::open_source(reader.sound().expect("read").expect("sound")).expect("its sound");
    let open_end = TickSpan::new(Tick(0), Tick(i64::MAX / 2)).expect("a span");
    let mut frames = video.frames(open_end, FrameShape::Planes, Step::Every).expect("read").pictures();
    let first = frames.next().expect("a picture").expect("decoded");
    assert_eq!(first.start, reader.reach().expect("held").span.start());

    let mut n = 2;
    // the pieces of the store are 1 MiB, more than a segment of these small pictures
    while reader.frames().first() < 4 * FRAMES {
        push(&mut t, &segment(100_000 + n * 2_000), None);
        n += 1;
        assert!(n < 400, "nothing was dropped");
    }
    let held = reader.store().memory_held().expect("told").expect("in memory");
    assert!(held.bytes <= 8 << 20, "{held:?}");
    let index = reader.frames();
    let start = reader.reach().expect("held").span.start();
    assert_eq!(index.frame(index.first()).map(|f| (f.span.start(), f.keyframe)), Some((start, true)));

    // on from where it stood: what its decoder held, then what is held now, each the picture its place names
    let mut past = 0;
    for f in frames.by_ref() {
        let f = f.expect("decoded");
        // the last ones are placed once more come
        let placed = index.ordinal_at(f.start).filter(|o| index.frame(*o).is_some_and(|p| p.span.start() == f.start));
        if let Some(o) = placed {
            assert_eq!(stamp(&f), o % FRAMES);
            past += 1;
        }
    }
    assert!(past >= FRAMES, "{past} pictures of what is held");
    // a seek before what is held gives what is held
    let before = TickSpan::new(Tick(0), Tick(start.0 + S)).expect("a span");
    let shown = video
        .frames(before, FrameShape::Planes, Step::Every)
        .expect("read")
        .pictures()
        .next()
        .expect("a picture")
        .expect("decoded");
    assert_eq!(shown.start, start);
    let mut heard = [0.0; 960];
    let after = TickSpan::new(start, Tick(start.0 + S)).expect("a span");
    let shape = eventfull_sound::SoundRead::info(&sound).shape();
    let n = sound.sound(after, shape).expect("sought").read(&mut heard).expect("read");
    assert_eq!(n, heard.len(), "sound from the first tick held");
}
