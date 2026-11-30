//! The frame index by a packet scan: a variable-rate recording's index against its decoded frames, a file indexed
//! while it is written, a jump.

use std::fs::OpenOptions;
use std::io::Write as _;
use std::path::Path;

use eventfull_ffmpeg::synth::{self, Recording};
use eventfull_ffmpeg::{FrameScan, ScannedIndex, VideoOptions, VideoReader, scan};
use eventfull_picture::{FrameIndex, FrameShape, HwDecode, Step};
use eventfull_time::{Tick, TickSpan};
use exact_units::Millis;

/// Packets a step of the growing scan reads at most.
const STEP_PACKETS: usize = 64;

/// Four seconds at a variable rate: frames of 1, 2, 3 and 1 sixtieths of a second, a keyframe every 12 frames, two
/// B-frames between references, each frame stamped with its index.
fn variable() -> Recording {
    Recording {
        width: synth::WIDTH,
        height: synth::HEIGHT,
        length: Millis::new(4_000),
        fps: 60,
        gop: 12,
        cuts: vec![Millis::new(1_500)],
        jump: None,
        audio: true,
        b_frames: 2,
        stamp: true,
        durations: vec![1, 2, 3, 1],
    }
}

/// Each decoded frame: its start and keyframe flag.
fn decoded(path: &Path) -> Vec<(Tick, bool)> {
    let mut video = VideoReader::open(path, VideoOptions::only(HwDecode::Software)).expect("its video");
    let all = TickSpan::new(Tick(0), Tick(i64::MAX / 2)).expect("ordered");
    let mut frames = video.frames(all, FrameShape::Planes, Step::Every).expect("a read");
    let mut out = Vec::new();
    while let Some(f) = frames.next_frame().expect("a frame") {
        out.push((f.start, f.keyframe));
    }
    out
}

/// Each indexed frame: its span and keyframe flag.
fn indexed(index: &ScannedIndex) -> Vec<(TickSpan, bool)> {
    (0..index.len()).map(|o| index.frame(o).expect("inside")).map(|f| (f.span, f.keyframe)).collect()
}

fn check_against_decode(path: &Path, rec: &Recording) {
    let index = scan(path).expect("a scan");
    assert!(index.is_complete(), "a scan to the end completes the index");
    let decoded = decoded(path);
    let indexed = indexed(&index);
    assert_eq!(indexed.len(), decoded.len(), "a frame indexed per frame decoded");
    for (i, ((span, key), (start, decoded_key))) in indexed.iter().zip(&decoded).enumerate() {
        assert_eq!(span.start(), *start, "frame {i} starts where it decodes");
        assert_eq!(key, decoded_key, "frame {i}'s keyframe flag");
        if let Some((next, _)) = decoded.get(i + 1) {
            assert_eq!(span.end(), *next, "frame {i} lasts until the next decoded frame");
        }
    }
    check_against_written(&indexed, rec);
    check_lookups(&index, &indexed);
}

/// The index against the frames as the recording wrote them.
fn check_against_written(indexed: &[(TickSpan, bool)], rec: &Recording) {
    // the containers keep times to their own time base: MKV's is a millisecond
    let near = |a: i64, b: i64| a.abs_diff(b) < 1_000_000;
    let written = synth::frame_spans(rec);
    assert_eq!(written.len(), indexed.len(), "a frame indexed per frame written");
    for (i, ((span, _), (start, end))) in indexed.iter().zip(&written).enumerate() {
        assert!(near(span.start().0, *start), "frame {i} starts where it was written: {span:?}, {start}");
        if let Some((next, _)) = written.get(i + 1) {
            assert!(near(span.end().0, *next), "frame {i} ends where the next starts: {span:?}, {next}");
        } else {
            // the last frame lasts its packet's duration, which each muxer keeps its own way
            let longest = rec.durations.iter().max().map_or(1, |d| i64::from(*d)) * 1_000_000_000 / i64::from(rec.fps);
            let lasts = span.end().0 - span.start().0;
            assert!(lasts > 0, "the last frame lasts: {span:?}");
            assert!(
                lasts <= longest + 1_000_000,
                "the last frame lasts its packet's duration: {span:?}, written to {end}"
            );
        }
    }
}

/// Keyframes flagged and the ordinal at a tick.
fn check_lookups(index: &ScannedIndex, indexed: &[(TickSpan, bool)]) {
    let keyframes = indexed.iter().filter(|f| f.1).count();
    assert!(keyframes > 1, "keyframes are flagged, not every frame: {keyframes}");
    assert!(keyframes < indexed.len() / 4, "keyframes are flagged, not every frame: {keyframes}");
    let (last, _) = indexed.last().expect("frames");
    let first = indexed.first().expect("frames").0.start();
    assert_eq!(
        index.ordinal_at(Tick(last.start().0 - 1)),
        Some(index.len() - 2),
        "the ordinal before the last start"
    );
    assert_eq!(index.ordinal_at(Tick(first.0 - 1)), None, "nothing before the first frame");
}

#[test]
fn a_variable_rate_index_matches_the_decoded_frames() {
    let dir = tempfile::tempdir().expect("a scratch folder");
    let rec = variable();
    for name in ["recording.mp4", "recording.mkv"] {
        let path = dir.path().join(name);
        synth::write(&path, &rec).expect("a synthetic recording");
        check_against_decode(&path, &rec);
    }
}

#[test]
fn a_jump_leaves_a_gap_in_the_index() {
    let dir = tempfile::tempdir().expect("a scratch folder");
    let rec = Recording {
        jump: Some((Millis::new(1_000), Millis::new(2_000))),
        ..variable()
    };
    let path = dir.path().join("recording.mkv");
    synth::write(&path, &rec).expect("a synthetic recording");
    check_against_decode(&path, &rec);
    let index = scan(&path).expect("a scan");
    let before = index.ordinal_at(Tick(1_500_000_000)).and_then(|o| index.frame(o)).expect("a frame before the jump");
    assert!(before.span.end().0 >= 2_000_000_000, "the frame before the jump lasts over it: {:?}", before.span);
}

#[test]
fn a_file_being_written_is_indexed_as_it_grows() {
    let dir = tempfile::tempdir().expect("a scratch folder");
    let rec = Recording { length: Millis::new(8_000), ..variable() };
    for name in ["recording.ts", "recording.mkv"] {
        let whole = dir.path().join(name);
        synth::write(&whole, &rec).expect("a synthetic recording");
        let bytes = std::fs::read(&whole).expect("its bytes");
        let growing = dir.path().join(format!("growing-{name}"));
        let mut file = OpenOptions::new().create_new(true).append(true).open(&growing).expect("a new file");
        let chunk = bytes.len() / 8;
        let mut written = 0;
        let mut put = |file: &mut std::fs::File, to: usize| {
            file.write_all(bytes.get(written..to).expect("inside")).expect("written");
            file.flush().expect("flushed");
            written = to;
        };
        put(&mut file, chunk);
        let mut scan_on = FrameScan::open(&growing).expect("a scan of the first part");
        let index = scan_on.index();
        let mut lens = Vec::new();
        for part in 2..=8 {
            while !scan_on.read_on(STEP_PACKETS).expect("a step").at_end {}
            assert!(!index.is_complete(), "the index of a file being written is not complete");
            lens.push(index.len());
            put(&mut file, if part == 8 { bytes.len() } else { chunk * part });
        }
        while !scan_on.read_on(STEP_PACKETS).expect("a step").at_end {}
        let counts = scan_on.counts();
        let grown = scan_on.finish();
        assert!(lens.is_sorted_by(|a, b| a < b), "{name}: the index grows with the file: {lens:?}");
        assert!(lens.first().is_some_and(|l| *l > 0), "{name}: the first part has frames: {lens:?}");
        assert!(grown.is_complete(), "finished");
        assert_eq!(counts.late, 0, "{name}: no frame came after a later one was final: {counts:?}");
        let complete = scan(&whole).expect("a scan of the whole file");
        assert_eq!(grown.to_list(), complete.to_list(), "{name}: grown as the whole file's");
    }
}
