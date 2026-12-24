//! Packets a decoder refuses as invalid data: every read goes on past them and tells which packet it was, on one
//! thread and on several, at the end, inside, and as the first packet on changed parameters; a stream of which
//! nothing decodes is an error.

use std::num::{NonZeroU16, NonZeroU32, NonZeroUsize};
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use eventfull_ffmpeg::synth::{self, Recording, WriteOptions};
use eventfull_ffmpeg::{
    DecodeThreads, DecodedSound, DecodedVideo, FfmpegError, Filtered, FrameSink, HeldPacket, MediaSource, MemoryPackets, Next,
    PACKET_PADDING, PacketBytes, PacketKind, PacketSource, Pump, PumpOptions, Pumped, SkippedPacket, SkippedPackets, SoundEdit,
    SoundReader, SourceError, SpanEnd, StreamParams, Threaded, VideoOptions, VideoReader,
};
use eventfull_picture::{FrameShape, HwDecode, Step};
use eventfull_sound::SoundShape;
use eventfull_time::{Tick, TickSpan, Ticks};
use exact_units::Millis;

const SECOND: i64 = 1_000_000_000;

/// How many frames of video the recording holds.
const FRAMES: usize = 60;

/// Two seconds at 30 fps, a keyframe every half second, `b_frames` between references, the tone.
fn recording(b_frames: u32) -> Recording {
    Recording {
        width: synth::WIDTH,
        height: synth::HEIGHT,
        length: Millis::new(2_000),
        fps: 30,
        gop: 15,
        cuts: vec![],
        jump: None,
        audio: true,
        b_frames,
        stamp: true,
        durations: Vec::new(),
    }
}

/// The packets of `recordings` as files one after another.
fn packets(recordings: &[(Recording, WriteOptions)]) -> MemoryPackets {
    let dir = tempfile::tempdir().expect("scratch");
    let packets = MemoryPackets::new();
    let mut writer = packets.writer();
    for (i, (rec, options)) in recordings.iter().enumerate() {
        let path = dir.path().join(format!("{i}.mp4"));
        synth::write_with(&path, rec, *options).expect("a synthetic recording");
        let pump = Pump::open(Path::new(&path), PumpOptions::default()).expect("open");
        pump.run(&mut [&mut writer], &mut [], &AtomicBool::new(false)).expect("read");
    }
    packets.end();
    packets
}

fn one(b_frames: u32) -> MemoryPackets {
    packets(&[(recording(b_frames), WriteOptions::default())])
}

/// Where a packet lies: its stream, its timestamps, and its span on the media clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Place {
    stream: usize,
    dts: Option<i64>,
    span: TickSpan,
}

/// Where each packet of `kind` lies, in decode order.
fn places(packets: &MemoryPackets, kind: PacketKind) -> Vec<Place> {
    let mut source = packets.source();
    let mut stream = source.streams().iter().find(|s| s.kind == kind).expect("a stream of the kind").clone();
    let mut out = Vec::new();
    loop {
        match source.next().expect("a packet") {
            Next::Packet(p) if p.stream == stream.index => {
                let (num, den) = (i128::from(stream.time_base.num), i128::from(stream.time_base.den));
                let at =
                    |ts: i64| Tick(i64::try_from(i128::from(ts) * num * i128::from(SECOND) / den - source.origin_ns()).expect("a tick"));
                let pts = p.pts.expect("a time");
                let span = TickSpan::new(at(pts), at(pts + p.duration)).expect("ordered");
                out.push(Place { stream: p.stream, dts: p.dts, span });
            }
            Next::Params(p) if p.index == stream.index => stream = p,
            Next::Packet(_) | Next::Params(_) => {}
            Next::Pending | Next::End => return out,
        }
    }
}

/// A source whose packets at `broken` are damaged: a sound packet cut to its first half, a video packet all ones;
/// with `untimed` they lose their timestamps too.
struct Broken {
    inner: Box<dyn PacketSource>,
    broken: Vec<Place>,
    untimed: bool,
}

impl Broken {
    fn source(packets: &MemoryPackets, broken: &[Place], untimed: bool) -> MediaSource {
        MediaSource::Packets(Box::new(Self {
            inner: Box::new(packets.source()),
            broken: broken.to_vec(),
            untimed,
        }))
    }
}

impl PacketSource for Broken {
    fn streams(&self) -> &[StreamParams] {
        self.inner.streams()
    }

    fn origin_ns(&self) -> i128 {
        self.inner.origin_ns()
    }

    fn length(&self) -> Option<Ticks> {
        self.inner.length()
    }

    fn seek(&mut self, at: Tick) -> Result<(), SourceError> {
        self.inner.seek(at)
    }

    fn next(&mut self) -> Result<Next, SourceError> {
        let next = self.inner.next()?;
        let Next::Packet(p) = next else {
            return Ok(next);
        };
        if !self.broken.iter().any(|b| b.stream == p.stream && b.dts == p.dts) {
            return Ok(Next::Packet(p));
        }
        let video = self.inner.streams().iter().any(|s| s.index == p.stream && s.kind == PacketKind::Video);
        let mut bytes = if video {
            vec![0xff; p.bytes.len()]
        } else {
            p.bytes.get(..p.bytes.len() / 2).unwrap_or_default().to_vec()
        };
        bytes.extend_from_slice(&[0; PACKET_PADDING]);
        let (pts, dts) = if self.untimed { (None, None) } else { (p.pts, p.dts) };
        Ok(Next::Packet(HeldPacket { bytes: PacketBytes::new(bytes)?, pts, dts, ..p }))
    }

    fn wait(&mut self, max: Duration) -> Result<(), SourceError> {
        self.inner.wait(max)
    }

    fn name(&self) -> String {
        self.inner.name()
    }
}

/// What a pump told a sink: each frame's start, each sound's start, the packets skipped.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct Told {
    video: Vec<Tick>,
    sound: Vec<Tick>,
    skipped: Vec<SkippedPacket>,
}

impl FrameSink for Told {
    fn video(&mut self, frame: &DecodedVideo<'_>) -> Result<(), FfmpegError> {
        self.video.push(frame.start());
        Ok(())
    }

    fn sound(&mut self, sound: &DecodedSound<'_>) -> Result<(), FfmpegError> {
        self.sound.push(sound.start());
        Ok(())
    }

    fn skipped(&mut self, packet: &SkippedPacket) -> Result<(), FfmpegError> {
        self.skipped.push(*packet);
        Ok(())
    }

    fn finish(&mut self, _pumped: &Pumped) -> Result<(), FfmpegError> {
        Ok(())
    }
}

fn on(threads: u16) -> VideoOptions {
    VideoOptions::only(HwDecode::Software).with_threads(DecodeThreads::count(threads))
}

fn open(source: MediaSource, threads: u16) -> Pump {
    Pump::open_source(source, PumpOptions { video: Some(on(threads)), sound: true }).expect("open")
}

/// What a pump of all of `source` tells, its video on `threads`.
fn pumped(source: MediaSource, threads: u16) -> Result<Told, FfmpegError> {
    let mut told = Told::default();
    open(source, threads).run(&mut [], &mut [&mut told], &AtomicBool::new(false))?;
    Ok(told)
}

/// The kinds and spans of `skipped`, each refused as invalid data.
fn spans(skipped: &[SkippedPacket]) -> Vec<(PacketKind, Option<TickSpan>)> {
    for s in skipped {
        assert_eq!(s.cause.to_string(), "Invalid data found when processing input");
    }
    skipped.iter().map(|s| (s.kind, s.span)).collect()
}

fn invalid_data<T>(result: Result<T, FfmpegError>, step: &str) {
    match result {
        Err(FfmpegError::Ffmpeg { step: at, source }) => {
            assert_eq!((at, source.to_string().as_str()), (step, "Invalid data found when processing input"));
        }
        Err(e) => panic!("another error: {e}"),
        Ok(_) => panic!("a stream of which nothing decodes is an error"),
    }
}

/// Packet `i` of `places`.
fn nth(places: &[Place], i: usize) -> Place {
    *places.get(i).expect("a packet of the recording")
}

fn stereo() -> SoundShape {
    SoundShape {
        rate: NonZeroU32::new(48_000).expect("a rate"),
        channels: NonZeroU16::new(2).expect("two channels"),
    }
}

/// A list a reader's callback fills.
fn list() -> (Arc<Mutex<Vec<SkippedPacket>>>, impl FnMut(&SkippedPacket) + Send + 'static) {
    let list = Arc::new(Mutex::new(Vec::new()));
    let into = Arc::clone(&list);
    (list, move |p: &SkippedPacket| into.lock().expect("no panic").push(*p))
}

fn taken(list: &Mutex<Vec<SkippedPacket>>) -> Vec<(PacketKind, Option<TickSpan>)> {
    spans(&std::mem::take(&mut *list.lock().expect("no panic")))
}

#[test]
fn a_pump_goes_past_a_sound_packet_cut_short() {
    let packets = one(0);
    let whole = pumped(Broken::source(&packets, &[], false), 1).expect("the whole read");
    assert_eq!(whole.skipped, []);
    let sound = places(&packets, PacketKind::Sound);
    for i in [sound.len() / 2, sound.len() - 1] {
        let bad = nth(&sound, i);
        let told = pumped(Broken::source(&packets, &[bad], false), 1).expect("the read goes on");
        assert_eq!(spans(&told.skipped), [(PacketKind::Sound, Some(bad.span))]);
        assert_eq!(told.skipped.iter().map(|s| s.stream).collect::<Vec<_>>(), [bad.stream]);
        let lost: Vec<Tick> = whole.sound.iter().copied().filter(|t| !told.sound.contains(t)).collect();
        assert_eq!(lost, [bad.span.start()], "only its own sound is lost");
        assert_eq!(told.video, whole.video);
    }
}

#[test]
fn a_pump_goes_past_a_broken_video_packet_on_any_threads() {
    for b_frames in [0, 2] {
        let packets = one(b_frames);
        let video = places(&packets, PacketKind::Video);
        assert_eq!(video.len(), FRAMES);
        for threads in [1, 2, 4, 7] {
            for i in [16, 31, FRAMES - 8, FRAMES - 3, FRAMES - 1] {
                let bad = nth(&video, i);
                let told = pumped(Broken::source(&packets, &[bad], false), threads).expect("the read goes on");
                let case = format!("{b_frames} b-frames, {threads} threads, packet {i}");
                assert_eq!(spans(&told.skipped), [(PacketKind::Video, Some(bad.span))], "{case}");
                assert!(!told.video.contains(&bad.span.start()), "{case}");
                assert!(told.video.len() >= FRAMES - 4, "{case}: {} frames", told.video.len());
            }
        }
    }
}

#[test]
fn a_packet_without_a_time_is_told_without_a_span() {
    let packets = one(0);
    let bad = nth(&places(&packets, PacketKind::Sound), 20);
    let told = pumped(Broken::source(&packets, &[bad], true), 1).expect("the read goes on");
    assert_eq!(spans(&told.skipped), [(PacketKind::Sound, None)]);
}

#[test]
fn a_stream_of_which_nothing_decodes_is_an_error() {
    let packets = one(0);
    let sound = places(&packets, PacketKind::Sound);
    let video = places(&packets, PacketKind::Video);
    let all = TickSpan::new(Tick(0), Tick(2 * SECOND)).expect("ordered");
    for threads in [1, 4] {
        invalid_data(pumped(Broken::source(&packets, &video, false), threads), "decode the video");
    }
    invalid_data(pumped(Broken::source(&packets, &sound, false), 1), "decode the audio");
    let none = AtomicBool::new(false);
    let source = || Broken::source(&packets, &sound, false);
    invalid_data(open(source(), 1).run_ranges(&[all], &mut [&mut Told::default()], &none), "decode the audio");
    let end = SpanEnd::new(Tick(10 * SECOND));
    invalid_data(open(source(), 1).run_from(Tick(0), &end, &mut [&mut Told::default()], &none), "decode the audio");

    let mut reader = SoundReader::open_source(source()).expect("open");
    invalid_data(reader.sound(all, stereo()).map(|_| ()), "decode the audio");
    let mut reader = VideoReader::open_source(Broken::source(&packets, &video, false), on(1)).expect("open");
    invalid_data(reader.frames(all, FrameShape::Planes, Step::Every).map(|_| ()), "decode the video");
}

#[test]
fn a_read_over_ranges_tells_the_packet_on_the_output_clock() {
    let packets = one(0);
    let bad = nth(&places(&packets, PacketKind::Video), 40);
    let span = |a: i64, b: i64| TickSpan::new(Tick(a), Tick(b)).expect("ordered");
    // the packet lies in the second range only; the first ends before it
    let from = bad.span.start().0 - SECOND / 10;
    let ranges = [span(0, SECOND / 2), span(from, from + SECOND / 2)];
    let mut told = Told::default();
    open(Broken::source(&packets, &[bad], false), 1)
        .run_ranges(&ranges, &mut [&mut told], &AtomicBool::new(false))
        .expect("the read goes on");
    let out = |t: Tick| Tick(t.0 - from + SECOND / 2);
    let expected = TickSpan::new(out(bad.span.start()), out(bad.span.end())).expect("ordered");
    assert_eq!(spans(&told.skipped), [(PacketKind::Video, Some(expected))]);
}

#[test]
fn a_read_from_a_keyframe_whose_only_sound_is_broken_ends_well() {
    let packets = one(0);
    let sound = places(&packets, PacketKind::Sound);
    // the last second and a half: more than the read's preroll of sound
    let from = Tick(3 * SECOND / 2);
    let tail: Vec<Place> = sound.iter().copied().filter(|p| p.span.end().0 >= from.0 - 5 * SECOND / 4).collect();
    let mut told = Told::default();
    let end = SpanEnd::new(Tick(10 * SECOND));
    open(Broken::source(&packets, &tail, false), 1)
        .run_from(from, &end, &mut [&mut told], &AtomicBool::new(false))
        .expect("a span may hold nothing else");
    assert_eq!(told.sound, []);
    assert!(!told.skipped.is_empty() && told.skipped.len() <= tail.len());
    assert_ne!(told.video, []);
}

#[test]
fn the_sinks_that_pass_frames_on_pass_a_skipped_packet_on() {
    let packets = one(0);
    let bad = nth(&places(&packets, PacketKind::Sound), 20);
    let edited = SoundEdit::new(stereo(), |_, _| {}, Told::default());
    let queue = NonZeroUsize::new(4).expect("a queue");
    let mut sink = Threaded::spawn("test", Filtered::new("null", edited), queue).expect("a thread");
    open(Broken::source(&packets, &[bad], false), 1)
        .run(&mut [], &mut [&mut sink], &AtomicBool::new(false))
        .expect("the read goes on");
    let told = sink.sink().expect("finished").sink().sink();
    assert_eq!(spans(&told.skipped), [(PacketKind::Sound, Some(bad.span))]);
}

#[test]
fn a_sound_reader_goes_past_a_broken_packet() {
    let packets = one(0);
    let bad = nth(&places(&packets, PacketKind::Sound), 40);
    let mut reader = SoundReader::open_source(Broken::source(&packets, &[bad], false)).expect("open");
    let (list, told) = list();
    reader.on_skipped(told);
    let mut span = reader.sound(TickSpan::new(Tick(0), Tick(2 * SECOND)).expect("ordered"), stereo()).expect("a read");
    let mut buffer = vec![0.0; 96_000];
    let mut read = 0;
    loop {
        match span.read(&mut buffer).expect("the read goes on") {
            0 => break,
            n => read += n,
        }
    }
    assert_eq!(read, 2 * 2 * 48_000, "both channels, to the end");
    assert_eq!(taken(&list), [(PacketKind::Sound, Some(bad.span))]);
}

#[test]
fn a_video_reader_goes_past_a_broken_packet() {
    let packets = one(0);
    let video = places(&packets, PacketKind::Video);
    let bad = nth(&video, 40);
    for threads in [1, 4] {
        let mut reader = VideoReader::open_source(Broken::source(&packets, &[bad], false), on(threads)).expect("open");
        let (list, told) = list();
        reader.on_skipped(told);
        let all = TickSpan::new(Tick(0), Tick(2 * SECOND)).expect("ordered");
        let mut frames = reader.frames(all, FrameShape::Planes, Step::Every).expect("a read");
        let mut starts = Vec::new();
        while let Some(frame) = frames.next_frame().expect("the read goes on") {
            starts.push(frame.start);
        }
        assert!(starts.len() >= FRAMES - 4 && !starts.contains(&bad.span.start()), "{threads} threads: {starts:?}");
        assert_eq!(taken(&list), [(PacketKind::Video, Some(bad.span))], "{threads} threads");
    }
}

/// Where the stream's parameters change, the first packet on the new ones goes to the new decoder by a path of its
/// own in each reader.
#[test]
fn the_first_packet_on_changed_parameters_may_be_broken() {
    let later = Recording { width: 640, height: 360, ..recording(0) };
    let options = WriteOptions {
        start: Millis::new(2_000),
        audio_rate: 44_100,
        ..WriteOptions::default()
    };
    let packets = packets(&[(recording(0), WriteOptions::default()), (later, options)]);
    let first = |kind| {
        *places(&packets, kind)
            .iter()
            .find(|p| p.span.start().0 >= 2 * SECOND - SECOND / 20)
            .expect("the second file")
    };
    let (video, sound) = (first(PacketKind::Video), first(PacketKind::Sound));
    let all = TickSpan::new(Tick(0), Tick(4 * SECOND)).expect("ordered");

    let told = pumped(Broken::source(&packets, &[video, sound], false), 1).expect("the read goes on");
    let mut kinds: Vec<PacketKind> = told.skipped.iter().map(|s| s.kind).collect();
    kinds.dedup();
    assert!(kinds.contains(&PacketKind::Video) && kinds.contains(&PacketKind::Sound), "{:?}", told.skipped);

    let mut reader = SoundReader::open_source(Broken::source(&packets, &[sound], false)).expect("open");
    let (list_of_sound, told) = list();
    reader.on_skipped(told);
    let mut span = reader.sound(all, stereo()).expect("a read");
    let mut buffer = vec![0.0; 96_000];
    while span.read(&mut buffer).expect("the read goes on") > 0 {}
    assert_eq!(taken(&list_of_sound), [(PacketKind::Sound, Some(sound.span))]);

    let mut reader = VideoReader::open_source(Broken::source(&packets, &[video], false), on(1)).expect("open");
    let (list_of_video, told) = list();
    reader.on_skipped(told);
    let mut frames = reader.frames(all, FrameShape::Planes, Step::Every).expect("a read");
    let mut last = Tick(0);
    while let Some(frame) = frames.next_frame().expect("the read goes on") {
        last = frame.start;
    }
    assert!(last.0 > 3 * SECOND, "the next keyframe decodes: {last:?}");
    let skipped = taken(&list_of_video);
    assert_eq!(skipped.first(), Some(&(PacketKind::Video, Some(video.span))), "{skipped:?}");
}

/// A sink that takes the frames and ignores what was skipped.
struct Deaf;

impl FrameSink for Deaf {
    fn finish(&mut self, _pumped: &Pumped) -> Result<(), FfmpegError> {
        Ok(())
    }
}

/// Recording packets with the video's packet 40 and the sound's packets 20 and 60 broken.
fn three_broken() -> (MemoryPackets, [Place; 3]) {
    let packets = one(0);
    let (video, sound) = (places(&packets, PacketKind::Video), places(&packets, PacketKind::Sound));
    let broken = [nth(&video, 40), nth(&sound, 20), nth(&sound, 60)];
    (packets, broken)
}

#[test]
fn a_whole_read_counts_what_it_skipped() {
    let (packets, broken) = three_broken();
    for threads in [1, 4] {
        let pumped = open(Broken::source(&packets, &broken, false), threads)
            .run(&mut [], &mut [&mut Deaf], &AtomicBool::new(false))
            .expect("the read goes on");
        assert_eq!(pumped.skipped, SkippedPackets { video: 1, sound: 2 }, "{threads} threads");
    }
    let pumped = open(Broken::source(&packets, &[], false), 1)
        .run(&mut [], &mut [&mut Deaf], &AtomicBool::new(false))
        .expect("the read");
    assert_eq!(pumped.skipped, SkippedPackets::default(), "nothing broken");
}

#[test]
fn a_read_over_ranges_counts_a_packet_it_tells_no_sink_of() {
    let (packets, [video, ..]) = three_broken();
    // the range starts past the broken packet, whose group of pictures it decodes from the keyframe before
    let from = video.span.end().0 + SECOND / 20;
    let range = TickSpan::new(Tick(from), Tick(from + SECOND / 20)).expect("ordered");
    let mut told = Told::default();
    let pumped = open(Broken::source(&packets, &[video], false), 1)
        .run_ranges(&[range], &mut [&mut told], &AtomicBool::new(false))
        .expect("the read goes on");
    assert_eq!(told.skipped, [], "outside the range");
    assert_eq!(pumped.skipped, SkippedPackets { video: 1, sound: 0 });
}

#[test]
fn a_read_from_a_keyframe_counts_what_it_skipped() {
    let (packets, broken) = three_broken();
    let end = SpanEnd::new(Tick(10 * SECOND));
    let pumped = open(Broken::source(&packets, &broken, false), 1)
        .run_from(Tick(0), &end, &mut [&mut Deaf], &AtomicBool::new(false))
        .expect("the read goes on");
    assert_eq!(pumped.skipped, SkippedPackets { video: 1, sound: 2 });
}
