//! The pump over synthetic recordings: zyablik's five proxies written in one read (remux, raw sound or FLAC, H.264 at
//! 2 fps, keyframes as JPEG, grey thumbnails), read back on the media clock; a jump, a cancel, a filter graph, and
//! the same proxies from a VA-API decode as from the CPU's, and the fallback where the device fails as it starts.

use std::num::{NonZeroU16, NonZeroU32, NonZeroUsize};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use eventfull_ffmpeg::synth::{self, Recording};
use eventfull_ffmpeg::{
    DecodeThreads, DecodedSound, DecodedVideo, EncodeSize, FfmpegError, Filtered, FrameSink, ImageOptions, ImageWriter, PacketKind,
    PacketSink, Pick, Pump, PumpOptions, Pumped, RawFormat, RawSound, RawVideo, Remux, SoundEncoder, SoundEncoderOptions, SoundReader,
    SourcePacket, ThreadKind, Threaded, VideoEncoder, VideoEncoderOptions, VideoOptions, VideoReader, devices, probe,
};
use eventfull_picture::{FrameRate, FrameShape, HwDecode, PixelFormat, Step};
use eventfull_sound::SoundShape;
use eventfull_time::{Tick, TickSpan};
use exact_units::Millis;

const THUMB_W: u32 = 64;
const THUMB_H: u32 = 36;
const AUDIO_RATE: u32 = 16_000;

fn recording() -> Recording {
    Recording {
        width: synth::WIDTH,
        height: synth::HEIGHT,
        length: Millis::new(12_000),
        fps: 30,
        gop: 60,
        cuts: vec![Millis::new(3_000), Millis::new(7_500)],
        jump: None,
        audio: true,
        b_frames: 0,
        stamp: false,
        durations: Vec::new(),
    }
}

fn rate(per_second: u32) -> FrameRate {
    FrameRate {
        num: NonZeroU32::new(per_second).expect("a rate"),
        den: NonZeroU32::MIN,
    }
}

fn stereo(rate: u32) -> SoundShape {
    SoundShape {
        rate: NonZeroU32::new(rate).expect("a rate"),
        channels: NonZeroU16::new(2).expect("two"),
    }
}

/// How the audio proxy is stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Audio {
    Raw(RawFormat),
    Flac,
}

/// The audio proxy's sink: raw samples or FLAC.
enum AudioSink {
    Raw(RawSound),
    Flac(SoundEncoder),
}

impl AudioSink {
    fn samples(&self) -> u64 {
        match self {
            Self::Raw(s) => s.samples(),
            Self::Flac(s) => s.samples(),
        }
    }

    fn sink(&mut self) -> &mut dyn FrameSink {
        match self {
            Self::Raw(s) => s,
            Self::Flac(s) => s,
        }
    }
}

/// What a decode into zyablik's proxies wrote.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Written {
    pumped: Pumped,
    thumbs: u64,
    video_frames: u64,
    audio_samples: u64,
    keyframes: Vec<i64>,
}

/// The proxy files in `dir`.
struct Paths {
    source: PathBuf,
    audio: PathBuf,
    video: PathBuf,
    keyframes: PathBuf,
    thumbs: PathBuf,
}

fn paths(dir: &Path, audio: Audio) -> Paths {
    Paths {
        source: dir.join("source.mp4"),
        audio: dir.join(match audio {
            Audio::Raw(RawFormat::F32) => "audio16k.f32",
            Audio::Raw(RawFormat::S16) => "audio16k.s16",
            Audio::Flac => "audio16k.flac",
        }),
        video: dir.join("video2fps.mp4"),
        keyframes: dir.join("keyframes"),
        thumbs: dir.join("thumbs10.u8"),
    }
}

impl FrameSink for AudioSink {
    fn sound(&mut self, sound: &DecodedSound<'_>) -> Result<(), FfmpegError> {
        self.sink().sound(sound)
    }

    fn finish(&mut self, pumped: &Pumped) -> Result<(), FfmpegError> {
        self.sink().finish(pumped)
    }
}

/// Where the pump runs its frame sinks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sinks {
    /// On the pump's thread.
    Inline,
    /// Each on a thread of its own behind a queue of this many frames.
    Threaded(usize),
}

/// zyablik's one decode with its default settings: the five proxies from one pump.
fn proxies(source: &Path, dir: &Path, decode: VideoOptions, audio: Audio, audio_rate: u32, cancel: bool) -> Result<Written, FfmpegError> {
    proxies_on(source, dir, decode, audio, audio_rate, cancel, Sinks::Inline)
}

/// The five proxies of [`proxies`], with the frame sinks run where `sinks` says.
fn proxies_on(
    source: &Path,
    dir: &Path,
    decode: VideoOptions,
    audio: Audio,
    audio_rate: u32,
    cancel: bool,
    sinks: Sinks,
) -> Result<Written, FfmpegError> {
    std::fs::create_dir_all(dir).expect("a broadcast directory");
    let p = paths(dir, audio);
    let pump = Pump::open(source, PumpOptions { video: Some(decode), sound: true })?;
    let mut remux = Remux::create(&p.source, &pump)?;
    let thumbs_shape = FrameShape::Scaled {
        width: NonZeroU32::new(THUMB_W).expect("a width"),
        height: NonZeroU32::new(THUMB_H).expect("a height"),
        format: PixelFormat::Gray,
    };
    let thumbs = RawVideo::create(&p.thumbs, thumbs_shape, Step::Rate(rate(10)))?;
    let video = VideoEncoder::create(
        &p.video,
        VideoEncoderOptions {
            encoder: "libx264".to_owned(),
            options: vec![("crf".to_owned(), "23".to_owned()), ("preset".to_owned(), "veryfast".to_owned())],
            size: EncodeSize::Width(NonZeroU32::new(640).expect("a width")),
            step: Step::Rate(rate(2)),
            gop: NonZeroU32::new(20),
            restart: None,
        },
    )?;
    let keyframes = ImageWriter::create(&p.keyframes, ImageOptions { pick: Pick::Keyframes, quality: 3 })?;
    let shape = stereo(audio_rate);
    let sound = match audio {
        Audio::Raw(format) => AudioSink::Raw(RawSound::create(&p.audio, shape, format)?),
        Audio::Flac => AudioSink::Flac(SoundEncoder::create(
            &p.audio,
            &SoundEncoderOptions { encoder: "flac".to_owned(), options: Vec::new(), shape },
        )?),
    };
    let cancel = AtomicBool::new(cancel);
    match sinks {
        Sinks::Inline => {
            let (mut thumbs, mut video, mut keyframes, mut sound) = (thumbs, video, keyframes, sound);
            let pumped = pump.run(&mut [&mut remux], &mut [&mut thumbs, &mut video, &mut keyframes, &mut sound], &cancel)?;
            Ok(Written {
                pumped,
                thumbs: thumbs.frames(),
                video_frames: video.frames(),
                audio_samples: sound.samples(),
                keyframes: keyframes.times().iter().map(|t| t.0 / 1_000_000).collect(),
            })
        }
        Sinks::Threaded(queue) => {
            let queue = NonZeroUsize::new(queue).expect("a queue");
            let mut thumbs = Threaded::spawn("thumbs", thumbs, queue)?;
            let mut video = Threaded::spawn("video", video, queue)?;
            let mut keyframes = Threaded::spawn("keyframes", keyframes, queue)?;
            let mut sound = Threaded::spawn("sound", sound, queue)?;
            let pumped = pump.run(&mut [&mut remux], &mut [&mut thumbs, &mut video, &mut keyframes, &mut sound], &cancel)?;
            let finished = "finished";
            Ok(Written {
                pumped,
                thumbs: thumbs.sink().expect(finished).frames(),
                video_frames: video.sink().expect(finished).frames(),
                audio_samples: sound.sink().expect(finished).samples(),
                keyframes: keyframes.sink().expect(finished).times().iter().map(|t| t.0 / 1_000_000).collect(),
            })
        }
    }
}

fn cpu() -> VideoOptions {
    VideoOptions::only(HwDecode::Software)
}

fn write(dir: &Path, name: &str, rec: &Recording) -> PathBuf {
    let path = dir.join(name);
    synth::write(&path, rec).expect("a synthetic recording");
    path
}

/// Samples `from .. from + count` of a raw audio proxy, both channels.
fn raw(path: &Path, format: RawFormat, from: usize, count: usize) -> Vec<[f32; 2]> {
    let bytes = std::fs::read(path).expect("raw sound");
    let width = 2 * format.bytes();
    let value = |b: &[u8]| match format {
        RawFormat::F32 => f32::from_le_bytes(b.try_into().expect("4 bytes")),
        RawFormat::S16 => f32::from(i16::from_le_bytes(b.try_into().expect("2 bytes"))) / 32_768.0,
    };
    bytes
        .chunks(width)
        .skip(from)
        .take(count)
        .map(|s| {
            let (l, r) = s.split_at(format.bytes());
            [value(l), value(r)]
        })
        .collect()
}

/// Samples `from .. from + count` of the FLAC proxy, read back through the sound reader at its own rate.
fn flac(path: &Path, from: usize, count: usize) -> Vec<[f32; 2]> {
    let mut reader = SoundReader::open(path).expect("open the FLAC proxy");
    let ns = |k: usize| i64::try_from(k).expect("short") * 1_000_000_000 / i64::from(AUDIO_RATE);
    let span = TickSpan::new(Tick(ns(from)), Tick(ns(from + count))).expect("ordered");
    let mut stream = reader.sound(span, stereo(AUDIO_RATE)).expect("a span");
    let mut out = vec![0.0; count * 2];
    let mut got = 0;
    loop {
        let n = stream.read(out.get_mut(got..).expect("room")).expect("read");
        if n == 0 || got + n == out.len() {
            got += n;
            break;
        }
        got += n;
    }
    assert_eq!(got, count * 2, "the whole span");
    out.as_chunks::<2>().0.to_vec()
}

#[test]
fn every_proxy_is_on_the_media_clock() {
    let dir = tempfile::tempdir().expect("scratch");
    let rec = recording();
    let source = write(dir.path(), "recording.mp4", &rec);
    let out = dir.path().join("broadcast");
    let w = proxies(&source, &out, cpu(), Audio::Raw(RawFormat::F32), AUDIO_RATE, false).expect("the proxies");
    let p = paths(&out, Audio::Raw(RawFormat::F32));

    let video_end = w.pumped.video_end.expect("video").0;
    assert!((11_990_000_000..=12_000_000_000).contains(&video_end), "the last frame ends at 12 s: {video_end}");
    assert_eq!(w.pumped.decoded_on, Some(HwDecode::Software));
    assert_eq!(w.pumped.video_frames, 360, "30 frames a second over 12 s");
    assert_eq!(w.thumbs, 120, "10 thumbnails a second over 12 s");
    assert_eq!(w.video_frames, 24, "2 frames a second over 12 s");
    assert!(w.audio_samples.abs_diff(12 * 16_000) < 1_600, "{} samples", w.audio_samples);
    assert_eq!(w.keyframes, [0, 2_000, 4_000, 6_000, 8_000, 10_000], "a keyframe every 60 frames");
    check_thumbs(&p.thumbs, &rec);
    for ms in &w.keyframes {
        assert!(p.keyframes.join(format!("{ms}.jpg")).is_file(), "keyframe {ms}");
    }
    let audio = std::fs::metadata(&p.audio).expect("audio").len();
    assert_eq!(audio, w.audio_samples * 2 * 4, "two channels of floats");

    // the remux holds the source's streams unchanged; the video proxy is 640 wide at 2 fps
    let remuxed = probe(&p.source).expect("the remux");
    let original = probe(&source).expect("the recording");
    assert_eq!(remuxed.video.map(|v| (v.width, v.height)), original.video.map(|v| (v.width, v.height)));
    assert_eq!(remuxed.audio, original.audio);
    check_video_proxy(&p.video, &rec);
    check_tone(&p.audio);
}

/// The grey thumbnails: whole frames, each the scene's level at its slot of 10 Hz, in the full range.
fn check_thumbs(path: &Path, rec: &Recording) {
    let size = (THUMB_W * THUMB_H) as usize;
    let grey = std::fs::read(path).expect("thumbnails");
    assert_eq!(grey.len(), 120 * size, "whole frames");
    for (i, frame) in grey.chunks(size).enumerate() {
        let t = Millis::new(i64::try_from(i).expect("few thumbnails") * 100);
        // the recording's luma is in the video range 16 to 235; a thumbnail is full range, 0 to 255
        let want = (i32::from(synth::level(rec, t)) - 16) * 255 / 219;
        let got = i32::from(*frame.get(frame.len() / 2).expect("a thumbnail has pixels"));
        assert!((got - want).abs() <= 3, "thumbnail {i} at {t:?}: {got}, the scene is {want}");
    }
}

/// The video proxy: 640 by 360, a frame at each slot of 2 fps showing the scene at its slot.
fn check_video_proxy(path: &Path, rec: &Recording) {
    let mut proxy = VideoReader::open(path, cpu()).expect("the video proxy");
    assert_eq!((proxy.info().width, proxy.info().height), (640, 360));
    let span = TickSpan::new(Tick(0), Tick(12_000_000_000)).expect("ordered");
    let frames: Vec<_> = proxy.frames(span, FrameShape::Planes, Step::Every).expect("read").pictures().collect();
    assert_eq!(frames.len(), 24, "every frame of the proxy");
    for (i, f) in frames.iter().enumerate() {
        let f = f.as_ref().expect("a frame");
        assert_eq!(f.start.0, i64::try_from(i).expect("few") * 500_000_000, "frame {i} at its slot");
        let t = Millis::new(i64::try_from(i).expect("few") * 500);
        let luma = f.picture.planes().first().expect("luma");
        let got = i32::from(*luma.data.get(luma.data.len() / 2).expect("pixels"));
        let want = i32::from(synth::level(rec, t));
        assert!((got - want).abs() <= 3, "proxy frame {i}: {got}, the scene is {want}");
    }
}

/// The raw f32 audio proxy: the 440 Hz tone at 0.2 on both channels, in phase with the media clock.
fn check_tone(path: &Path) {
    let samples = raw(path, RawFormat::F32, 16_000, 8_000);
    for (k, s) in samples.iter().enumerate().skip(100) {
        let n = (16_000 + k) as f64 / f64::from(AUDIO_RATE);
        let want = (0.2 * (2.0 * std::f64::consts::PI * 440.0 * n).sin()) as f32;
        assert!((s[0] - want).abs() < 0.02 && (s[1] - want).abs() < 0.02, "sample {k}: {s:?}, the tone is {want}");
    }
}

#[test]
fn a_jump_in_the_timestamps_is_bridged() {
    let dir = tempfile::tempdir().expect("scratch");
    let rec = Recording {
        jump: Some((Millis::new(4_000), Millis::new(6_000))),
        ..recording()
    };
    let source = write(dir.path(), "recording.mp4", &rec);
    let w = proxies(&source, &dir.path().join("b"), cpu(), Audio::Raw(RawFormat::F32), AUDIO_RATE, false).expect("the proxies");
    assert_eq!(w.thumbs, 120, "the thumbnails keep the clock across the jump");
    assert_eq!(w.video_frames, 24, "so does the video proxy");
    assert!(w.audio_samples.abs_diff(12 * 16_000) < 1_600, "silence fills the jump: {}", w.audio_samples);
    let gap = raw(&dir.path().join("b").join("audio16k.f32"), RawFormat::F32, 4_200 * 16, 1_600 * 16);
    assert!(gap.iter().all(|s| *s == [0.0; 2]), "the jump is silent");
}

#[test]
fn every_audio_format_holds_the_same_tone() {
    let dir = tempfile::tempdir().expect("scratch");
    let source = write(
        dir.path(),
        "recording.mkv",
        &Recording { length: Millis::new(3_000), cuts: Vec::new(), ..recording() },
    );
    let (from, count) = (20_000, 8_000);
    let read = |audio: Audio| {
        let out = dir.path().join(format!("{audio:?}"));
        let w = proxies(&source, &out, cpu(), audio, AUDIO_RATE, false).expect("the proxies");
        let path = paths(&out, audio).audio;
        let size = std::fs::metadata(&path).expect("audio").len();
        match audio {
            Audio::Raw(format) => assert_eq!(size, w.audio_samples * 2 * format.bytes() as u64, "{audio:?}"),
            Audio::Flac => assert!(size > 0 && size < w.audio_samples * 2 * 2, "FLAC is smaller than raw: {size}"),
        }
        match audio {
            Audio::Raw(format) => raw(&path, format, from, count),
            Audio::Flac => flac(&path, from, count),
        }
    };
    let exact = read(Audio::Raw(RawFormat::F32));
    assert_eq!(exact.len(), count);
    assert!(exact.iter().any(|s| s[0].abs() > 0.1), "the tone is there");
    for audio in [Audio::Raw(RawFormat::S16), Audio::Flac] {
        let got = read(audio);
        let worst = exact
            .iter()
            .zip(&got)
            .map(|(a, b)| (a[0] - b[0]).abs().max((a[1] - b[1]).abs()))
            .fold(0.0, f32::max);
        assert!(worst < 2.0 / 32_768.0, "{audio:?}: off by {worst}");
    }
}

#[test]
fn sound_above_the_sources_rate_keeps_every_sample() {
    let dir = tempfile::tempdir().expect("scratch");
    let source = write(dir.path(), "recording.mp4", &Recording { length: Millis::new(3_000), ..recording() });
    let w = proxies(&source, &dir.path().join("a"), cpu(), Audio::Raw(RawFormat::F32), 96_000, false).expect("the proxies");
    // the AAC stream runs to the end of its last 1024-sample frame at 48 kHz: 3.008 s
    assert_eq!(w.audio_samples, 3_008 * 96, "twice the source's samples, none held back");
}

#[test]
fn a_cancel_stops_the_pump() {
    let dir = tempfile::tempdir().expect("scratch");
    let source = write(dir.path(), "recording.mp4", &Recording { length: Millis::new(1_000), ..recording() });
    let cancelled = proxies(&source, &dir.path().join("a"), cpu(), Audio::Raw(RawFormat::F32), AUDIO_RATE, true);
    assert!(matches!(cancelled, Err(FfmpegError::Cancelled)), "{cancelled:?}");
    let refused = ImageWriter::create(&dir.path().join("k"), ImageOptions { pick: Pick::Every, quality: 40 });
    assert!(matches!(refused, Err(FfmpegError::BadOption { what: "quality" })));
    let missing = VideoEncoder::create(
        &dir.path().join("v.mp4"),
        VideoEncoderOptions {
            encoder: "no_such_encoder".to_owned(),
            options: Vec::new(),
            size: EncodeSize::Source,
            step: Step::Every,
            gop: None,
            restart: None,
        },
    );
    assert!(matches!(missing, Err(FfmpegError::NoEncoder { .. })));
}

#[test]
fn a_filter_graph_feeds_a_sink() {
    let dir = tempfile::tempdir().expect("scratch");
    let rec = Recording {
        length: Millis::new(2_000),
        audio: false,
        cuts: Vec::new(),
        ..recording()
    };
    let source = write(dir.path(), "recording.mp4", &rec);
    let pump = Pump::open(&source, PumpOptions { video: Some(cpu()), sound: false }).expect("open");
    let shape = FrameShape::Scaled {
        width: NonZeroU32::new(80).expect("a width"),
        height: NonZeroU32::new(45).expect("a height"),
        format: PixelFormat::Gray,
    };
    let path = dir.path().join("every-other.u8");
    let raw = RawVideo::create(&path, shape, Step::Every).expect("raw");
    // every other frame, inverted: 60 frames in, 30 out
    let mut filtered = Filtered::new("select='not(mod(n\\,2))',negate", raw);
    let pumped = pump.run(&mut [], &mut [&mut filtered], &AtomicBool::new(false)).expect("pump");
    assert_eq!(pumped.video_frames, 60);
    assert_eq!(filtered.sink().frames(), 30);
    let bytes = std::fs::read(&path).expect("frames");
    assert_eq!(bytes.len(), 30 * 80 * 45);
    // negate inverts the source's luma, in the video range; the gray output is full range
    let want = (255 - i32::from(synth::level(&rec, Millis::new(0))) - 16) * 255 / 219;
    let got = i32::from(*bytes.get(80 * 45 / 2).expect("a pixel"));
    assert!((got - want).abs() <= 3, "inverted: {got}, want {want}");
}

/// Every file under `dir`, by its path relative to `dir`, with its bytes.
fn files(dir: &Path) -> std::collections::BTreeMap<PathBuf, Vec<u8>> {
    let mut out = std::collections::BTreeMap::new();
    let mut todo = vec![dir.to_owned()];
    while let Some(d) = todo.pop() {
        for entry in std::fs::read_dir(&d).expect("a proxy directory") {
            let path = entry.expect("an entry").path();
            if path.is_dir() {
                todo.push(path);
            } else {
                let bytes = std::fs::read(&path).expect("a proxy");
                out.insert(path.strip_prefix(dir).expect("under dir").to_owned(), bytes);
            }
        }
    }
    out
}

#[test]
fn vaapi_decode_writes_the_same_proxies_as_software() {
    let dir = tempfile::tempdir().expect("scratch");
    let source = write(dir.path(), "recording.mp4", &Recording { length: Millis::new(4_000), ..recording() });
    let audio = Audio::Raw(RawFormat::F32);
    let gpu = match proxies(&source, &dir.path().join("gpu"), VideoOptions::only(HwDecode::Vaapi), audio, AUDIO_RATE, false) {
        Err(FfmpegError::NoDevice { .. }) => {
            eprintln!("skipped: no VA-API device on this PC");
            return;
        }
        other => other.expect("decode on the GPU"),
    };
    let cpu = proxies(&source, &dir.path().join("cpu"), cpu(), audio, AUDIO_RATE, false).expect("decode on the CPU");
    assert_eq!(gpu.pumped.decoded_on, Some(HwDecode::Vaapi), "the GPU decoded the frames");
    let strip = |w: &Written| Written {
        pumped: Pumped { decoded_on: None, node: None, ..w.pumped },
        ..w.clone()
    };
    assert_eq!(strip(&gpu), strip(&cpu), "the same counts and keyframes");
    let (gpu, cpu) = (files(&dir.path().join("gpu")), files(&dir.path().join("cpu")));
    assert_eq!(gpu.keys().collect::<Vec<_>>(), cpu.keys().collect::<Vec<_>>(), "the same proxy files");
    for (path, bytes) in &gpu {
        assert!(cpu.get(path) == Some(bytes), "{} differs between the GPU and the CPU", path.display());
    }
}

/// The proxies of `source` decoded with `threads` and sinks run where `sinks` says, byte for byte as those of one
/// thread with every sink on the pump's thread.
fn same_proxies(source: &Path, dir: &Path, threads: DecodeThreads, sinks: Sinks) {
    let audio = Audio::Raw(RawFormat::F32);
    let one = proxies(source, &dir.join("one"), cpu(), audio, AUDIO_RATE, false).expect("one thread");
    let many = proxies_on(source, &dir.join("many"), cpu().with_threads(threads), audio, AUDIO_RATE, false, sinks).expect("threads");
    assert_eq!(one.pumped.decode_threads, Some(1), "one thread by default");
    let ran = many.pumped.decode_threads.expect("video");
    if threads.count > 0 {
        assert_eq!(ran, threads.count, "the decoder runs the threads asked for");
    }
    assert!(ran >= 1, "FFmpeg counts the threads it runs: {ran}");
    let many = Written {
        pumped: Pumped { decode_threads: Some(1), ..many.pumped },
        ..many
    };
    assert_eq!(one, many, "the same counts and keyframes");
    let (one, many) = (files(&dir.join("one")), files(&dir.join("many")));
    assert_eq!(one.keys().collect::<Vec<_>>(), many.keys().collect::<Vec<_>>(), "the same proxy files");
    for (path, bytes) in &one {
        assert!(many.get(path) == Some(bytes), "{} differs with {threads:?} and {sinks:?}", path.display());
    }
}

/// A recording with B-frames, so frame threads reorder and delay as they do on a broadcast.
fn b_frames() -> Recording {
    Recording { length: Millis::new(6_000), b_frames: 2, ..recording() }
}

#[test]
fn decoder_threads_write_the_same_proxies() {
    let dir = tempfile::tempdir().expect("scratch");
    let source = write(dir.path(), "recording.mp4", &b_frames());
    for (i, threads) in [
        DecodeThreads::count(4),
        DecodeThreads::count(0),
        DecodeThreads { count: 3, kind: ThreadKind::Frame },
        DecodeThreads { count: 3, kind: ThreadKind::Slice },
    ]
    .into_iter()
    .enumerate()
    {
        same_proxies(&source, &dir.path().join(i.to_string()), threads, Sinks::Inline);
    }
}

#[test]
fn sinks_on_their_own_threads_write_the_same_proxies() {
    let dir = tempfile::tempdir().expect("scratch");
    let source = write(dir.path(), "recording.mp4", &b_frames());
    same_proxies(&source, &dir.path().join("queue1"), DecodeThreads::ONE, Sinks::Threaded(1));
    same_proxies(&source, &dir.path().join("queue8"), DecodeThreads::count(4), Sinks::Threaded(8));
}

/// A sink that fails at its `fail`th frame, or panics there.
struct Failing {
    fail: usize,
    panics: bool,
    seen: usize,
}

impl FrameSink for Failing {
    fn video(&mut self, _frame: &DecodedVideo<'_>) -> Result<(), FfmpegError> {
        self.seen += 1;
        if self.seen < self.fail {
            return Ok(());
        }
        assert!(!self.panics, "the sink panics at frame {}", self.seen);
        Err(FfmpegError::BadOption { what: "failing" })
    }

    fn finish(&mut self, _pumped: &Pumped) -> Result<(), FfmpegError> {
        Ok(())
    }
}

#[test]
fn a_threaded_sinks_error_stops_the_pump() {
    let dir = tempfile::tempdir().expect("scratch");
    let source = write(dir.path(), "recording.mp4", &Recording { length: Millis::new(2_000), ..recording() });
    let pump = Pump::open(&source, PumpOptions { video: Some(cpu()), sound: false }).expect("open");
    let failing = Failing { fail: 5, panics: false, seen: 0 };
    let mut sink = Threaded::spawn("failing", failing, NonZeroUsize::MIN).expect("a thread");
    let got = pump.run(&mut [], &mut [&mut sink], &AtomicBool::new(false));
    assert!(matches!(got, Err(FfmpegError::BadOption { what: "failing" })), "the sink's own error: {got:?}");
}

#[test]
fn a_threaded_sinks_panic_reaches_the_pump() {
    let dir = tempfile::tempdir().expect("scratch");
    let source = write(dir.path(), "recording.mp4", &Recording { length: Millis::new(2_000), ..recording() });
    let pump = Pump::open(&source, PumpOptions { video: Some(cpu()), sound: false }).expect("open");
    let failing = Failing { fail: 5, panics: true, seen: 0 };
    let mut sink = Threaded::spawn("panics", failing, NonZeroUsize::MIN).expect("a thread");
    let run = std::panic::AssertUnwindSafe(|| pump.run(&mut [], &mut [&mut sink], &AtomicBool::new(false)));
    let panic = std::panic::catch_unwind(run).expect_err("the panic goes on in the pump's thread");
    let message = panic.downcast_ref::<String>().map_or("", String::as_str);
    assert!(message.contains("the sink panics at frame 5"), "the sink's panic: {message}");
}

/// A remux from the first video keyframe at or after `from`: a cut copied without a decode, starting mid-stream.
struct Cut {
    remux: Remux,
    from: Tick,
    started: bool,
}

impl PacketSink for Cut {
    fn packet(&mut self, packet: &SourcePacket<'_>) -> Result<(), FfmpegError> {
        let starts = packet.kind() == PacketKind::Video && packet.keyframe() && packet.start().is_some_and(|t| t >= self.from);
        self.started |= starts;
        if self.started { self.remux.packet(packet) } else { Ok(()) }
    }

    fn finish(&mut self) -> Result<(), FfmpegError> {
        self.remux.finish()
    }
}

/// The start of each video frame a pump gives.
#[derive(Default)]
struct Starts(Vec<Tick>);

impl FrameSink for Starts {
    fn video(&mut self, frame: &DecodedVideo<'_>) -> Result<(), FfmpegError> {
        self.0.push(frame.start());
        Ok(())
    }

    fn finish(&mut self, _pumped: &Pumped) -> Result<(), FfmpegError> {
        Ok(())
    }
}

/// The frame starts and the report of a pump of `path` decoding on `options`.
fn pumped_starts(path: &Path, options: VideoOptions) -> (Vec<Tick>, Pumped, HwDecode) {
    let pump = Pump::open(path, PumpOptions { video: Some(options), sound: false }).expect("open");
    let opened = pump.info().video.expect("a video").decode;
    let mut starts = Starts::default();
    let pumped = pump.run(&mut [], &mut [&mut starts], &AtomicBool::new(false)).expect("pump");
    (starts.0, pumped, opened)
}

/// A pump whose device fails within its first packets decodes the file on the fallback, each frame once, and says so.
///
/// The M1's VA-API driver fails on a file cut at a keyframe after the encoder's first, with B-frames. Where the
/// device decodes, or does not open, nothing falls back and the frames are the same.
#[test]
fn a_device_failing_as_it_starts_falls_back_in_a_pump() {
    let dir = tempfile::tempdir().expect("scratch");
    let rec = Recording { length: Millis::new(4_000), b_frames: 2, gop: 30, ..recording() };
    let source = write(dir.path(), "recording.mp4", &rec);
    let cut = dir.path().join("cut.mp4");
    let pump = Pump::open(&source, PumpOptions { video: None, sound: false }).expect("open");
    let mut sink = Cut {
        remux: Remux::create(&cut, &pump).expect("a remux"),
        from: Tick(2_000_000_000),
        started: false,
    };
    pump.run(&mut [&mut sink], &mut [], &AtomicBool::new(false)).expect("cut");

    let (cpu, ..) = pumped_starts(&cut, VideoOptions::only(HwDecode::Software));
    let (gpu, pumped, opened) = pumped_starts(
        &cut,
        VideoOptions {
            device: HwDecode::Vaapi,
            fallback: HwDecode::Software,
            threads: DecodeThreads::ONE,
            ..VideoOptions::default()
        },
    );
    assert_eq!(cpu.len(), 60, "two seconds from the cut");
    assert_eq!(gpu, cpu, "the same frames");
    let fails = opened == HwDecode::Vaapi && !devices().contains(&HwDecode::Vaapi);
    assert_eq!(pumped.fallback.map(|f| (f.from, f.to)), fails.then_some((HwDecode::Vaapi, HwDecode::Software)));
    if fails {
        assert_eq!(pumped.decoded_on, Some(HwDecode::Software));
    }
}
