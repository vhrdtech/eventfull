//! The pump over ranges, sound through a filter graph and through an edit, and a mux of video and sound: what a
//! clip's render needs. The recordings are synthetic, each frame stamped with its index, a 440 Hz tone under them.

use std::num::{NonZeroU16, NonZeroU32};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use eventfull_ffmpeg::synth::{self, Recording};
use eventfull_ffmpeg::{
    DecodedSound, DecodedVideo, EncodeSize, FfmpegError, Filtered, FrameSink, Mux, MuxOptions, Pump, PumpOptions, Pumped, RawFormat,
    RawSound, SoundEdit, SoundEncoderOptions, SoundReader, VideoEncoderOptions, VideoOptions, VideoReader, probe,
};
use eventfull_picture::{FrameRate, FrameShape, HwDecode, Step};
use eventfull_sound::SoundShape;
use eventfull_time::{Tick, TickSpan};
use exact_units::Millis;

const RATE: u32 = 48_000;
const MS: i64 = 1_000_000;

/// Eight seconds at 30 fps, a keyframe every two seconds, B-frames, stamped.
fn stamped() -> Recording {
    Recording {
        width: synth::WIDTH,
        height: synth::HEIGHT,
        length: Millis::new(8_000),
        fps: 30,
        gop: 60,
        cuts: vec![Millis::new(4_000)],
        jump: None,
        audio: true,
        b_frames: 2,
        stamp: true,
        durations: Vec::new(),
    }
}

fn write(dir: &Path, rec: &Recording) -> PathBuf {
    let path = dir.join("recording.mp4");
    synth::write(&path, rec).expect("a synthetic recording");
    path
}

fn cpu() -> VideoOptions {
    VideoOptions::only(HwDecode::Software)
}

fn stereo() -> SoundShape {
    SoundShape {
        rate: NonZeroU32::new(RATE).expect("a rate"),
        channels: NonZeroU16::new(2).expect("two"),
    }
}

fn span(from_ms: i64, to_ms: i64) -> TickSpan {
    TickSpan::new(Tick(from_ms * MS), Tick(to_ms * MS)).expect("a span")
}

/// What a pump gave: each video frame's start, end and stamp; each sound's start and samples.
#[derive(Default)]
struct Seen {
    frames: Vec<(i64, i64, u32)>,
    sound: Vec<(i64, usize)>,
}

impl FrameSink for Seen {
    fn video(&mut self, frame: &DecodedVideo<'_>) -> Result<(), FfmpegError> {
        let luma = frame.planes().into_iter().next().expect("a luma plane");
        self.frames.push((frame.start().0, frame.end().0, synth::stamp(luma.data, luma.stride)));
        Ok(())
    }

    fn sound(&mut self, sound: &DecodedSound<'_>) -> Result<(), FfmpegError> {
        self.sound.push((sound.start().0, sound.samples()));
        Ok(())
    }

    fn finish(&mut self, _pumped: &Pumped) -> Result<(), FfmpegError> {
        Ok(())
    }
}

fn both() -> PumpOptions {
    PumpOptions { video: Some(cpu()), sound: true }
}

#[test]
fn ranges_play_back_to_back_from_the_frame_on_screen_at_each_start() {
    let dir = tempfile::tempdir().expect("scratch");
    let source = write(dir.path(), &stamped());
    let mut seen = Seen::default();
    let pump = Pump::open(&source, both()).expect("open");
    // 1.01 s is inside frame 30; the second range starts on a frame's edge, after a keyframe, and runs back in time
    let ranges = [span(1_010, 2_000), span(5_000, 5_500), span(500, 700)];
    let pumped = pump.run_ranges(&ranges, &mut [&mut seen], &AtomicBool::new(false)).expect("pump");
    let stamps: Vec<u32> = seen.frames.iter().map(|f| f.2).collect();
    let want: Vec<u32> = (30..60).chain(150..165).chain(15..21).collect();
    assert_eq!(stamps, want);
    // the first frame is given from the range's start, the next ones at their own times on the output clock
    let first = seen.frames.first().expect("frames");
    assert_eq!((first.0, first.1), (0, 31_000 * MS / 30 - 1_010 * MS));
    let second = seen.frames.iter().find(|f| f.2 == 150).expect("frame 150");
    assert_eq!(second.0, 990 * MS);
    let last = seen.frames.last().expect("frames");
    assert_eq!(last.1, 1_690 * MS);
    assert!(
        seen.frames.iter().zip(seen.frames.iter().skip(1)).all(|(a, b)| a.1 <= b.0 + 1),
        "frames follow each other"
    );
    assert_eq!(pumped.video_frames, 51);
    assert_eq!(pumped.video_end, Some(Tick(1_690 * MS)));
    // the sound is cut to the sample: 1.69 s at 48 kHz in all
    let samples: usize = seen.sound.iter().map(|s| s.1).sum();
    assert_eq!(samples, 1_690 * 48);
    assert_eq!(seen.sound.first().map(|s| s.0), Some(0));
    assert_eq!(pumped.sound_end, Some(Tick(1_690 * MS)));
}

#[test]
fn a_range_of_sound_only_starts_at_its_sample() {
    let dir = tempfile::tempdir().expect("scratch");
    let source = write(dir.path(), &stamped());
    let mut seen = Seen::default();
    let pump = Pump::open(&source, PumpOptions { video: None, sound: true }).expect("open");
    let pumped = pump.run_ranges(&[span(3_000, 3_250)], &mut [&mut seen], &AtomicBool::new(false)).expect("pump");
    assert_eq!(seen.frames.len(), 0, "no video decoded");
    assert_eq!(seen.sound.iter().map(|s| s.1).sum::<usize>(), 250 * 48);
    assert_eq!(pumped.sound_end, Some(Tick(250 * MS)));
}

/// Samples `from..to` of a raw f32 stereo file, the left channel.
fn left(path: &Path, from: usize, to: usize) -> Vec<f32> {
    let bytes = std::fs::read(path).expect("samples");
    bytes
        .as_chunks::<8>()
        .0
        .get(from..to)
        .expect("enough samples")
        .iter()
        .map(|s| f32::from_le_bytes([s[0], s[1], s[2], s[3]]))
        .collect()
}

fn peak(samples: &[f32]) -> f32 {
    samples.iter().fold(0.0, |m, v| m.max(v.abs()))
}

#[test]
fn a_sound_graph_mutes_a_stretch_of_the_media_clock() {
    let dir = tempfile::tempdir().expect("scratch");
    let source = write(dir.path(), &Recording { length: Millis::new(3_000), ..stamped() });
    let path = dir.path().join("sound.f32");
    let raw = RawSound::create(&path, stereo(), RawFormat::F32).expect("raw");
    let mut filtered = Filtered::new("null", raw).with_sound("volume=enable='between(t,1,2)':volume=0");
    let pump = Pump::open(&source, both()).expect("open");
    pump.run(&mut [], &mut [&mut filtered], &AtomicBool::new(false)).expect("pump");
    assert!(peak(&left(&path, 24_000, 47_000)) > 0.15, "the tone before");
    assert!(peak(&left(&path, 49_000, 95_000)) < 1e-6, "muted from 1 s to 2 s");
    assert!(peak(&left(&path, 97_000, 140_000)) > 0.15, "the tone after");
}

#[test]
fn a_sound_edit_changes_the_samples_a_sink_gets() {
    let dir = tempfile::tempdir().expect("scratch");
    let source = write(dir.path(), &Recording { length: Millis::new(3_000), ..stamped() });
    let path = dir.path().join("sound.f32");
    let raw = RawSound::create(&path, stereo(), RawFormat::F32).expect("raw");
    // silence from 0.5 s to 1 s of the output clock, sample by sample
    let mute = |first: i64, samples: &mut [f32]| {
        for (k, pair) in samples.chunks_mut(2).enumerate() {
            let n = first + i64::try_from(k).expect("short");
            if (24_000..48_000).contains(&n) {
                pair.fill(0.0);
            }
        }
    };
    let mut edit = SoundEdit::new(stereo(), mute, raw);
    let pump = Pump::open(&source, both()).expect("open");
    // over a range, so the edit counts the output clock
    pump.run_ranges(&[span(1_000, 3_000)], &mut [&mut edit], &AtomicBool::new(false)).expect("pump");
    assert_eq!(edit.sink().samples(), 96_000);
    assert!(peak(&left(&path, 0, 23_900)) > 0.15);
    assert!(peak(&left(&path, 24_000, 48_000)) == 0.0, "the edit's silence, exact to the sample");
    assert!(peak(&left(&path, 48_100, 96_000)) > 0.15);
}

#[test]
fn a_mux_writes_video_and_sound_into_one_file() {
    let dir = tempfile::tempdir().expect("scratch");
    let source = write(dir.path(), &stamped());
    let out = dir.path().join("clip.mp4");
    let options = MuxOptions {
        video: VideoEncoderOptions {
            encoder: "libx264".to_owned(),
            options: vec![("preset".to_owned(), "ultrafast".to_owned()), ("qp".to_owned(), "0".to_owned())],
            size: EncodeSize::Source,
            step: Step::Rate(FrameRate { num: NonZeroU32::new(30).expect("30"), den: NonZeroU32::MIN }),
            gop: None,
            restart: None,
        },
        sound: Some(SoundEncoderOptions { encoder: "aac".to_owned(), options: Vec::new(), shape: stereo() }),
    };
    let mut mux = Mux::create(&out, options).expect("mux");
    let pump = Pump::open(&source, both()).expect("open");
    pump.run_ranges(&[span(2_000, 3_000), span(6_000, 7_000)], &mut [&mut mux], &AtomicBool::new(false))
        .expect("pump");
    assert_eq!(mux.frames(), 60);
    assert_eq!(mux.samples(), 96_000);
    let info = probe(&out).expect("probe");
    assert!(info.video.is_some() && info.audio.is_some(), "one file holds both: {info:?}");
    // the frames are the ranges' frames, in order
    let mut reader = VideoReader::open(&out, cpu()).expect("reader");
    let mut frames = reader.frames(span(0, 2_000), FrameShape::Planes, Step::Every).expect("seek");
    let mut stamps = Vec::new();
    while let Some(frame) = frames.next_frame().expect("read") {
        let luma = frame.plane(0).expect("a luma plane");
        stamps.push(synth::stamp(luma.data, luma.stride));
    }
    let want: Vec<u32> = (60..90).chain(180..210).collect();
    assert_eq!(stamps, want);
    // and the tone plays through
    let mut sound = SoundReader::open(&out).expect("sound");
    let mut stream = sound.sound(span(100, 1_900), stereo()).expect("a span");
    let mut samples = Vec::new();
    let mut buf = vec![0.0; 2_000];
    loop {
        let n = stream.read(&mut buf).expect("read");
        if n == 0 {
            break;
        }
        samples.extend_from_slice(buf.get(..n).expect("n is at most the buffer"));
    }
    assert_eq!(samples.len(), 1_800 * 48 * 2);
    assert!(peak(&samples) > 0.15);
}
