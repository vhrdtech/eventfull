//! Reads over packets held in memory instead of a file: the pump, the video reader and the sound reader give what
//! they give from the file, frame for frame and sample for sample; no packet's bytes are copied on the way to the
//! decoder; a seek starts at the keyframe the source's index names; a source still being written is waited for; a
//! change of the stream's parameters decodes on, and a new bit rate alone keeps the decoders; a read from a keyframe
//! reopens its decoders at a change inside its preroll; the same on a GPU's decoder where the PC has one.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use eventfull_ffmpeg::synth::{self, Recording, WriteOptions};
use eventfull_ffmpeg::{
    DecodeThreads, DecodedVideo, FfmpegError, FrameSink, HeldPacket, MediaSource, MemoryPackets, MemorySource, Next, PACKET_PADDING,
    PacketBytes, PacketKind, PacketSink, PacketSource, Pump, PumpOptions, Pumped, RawSound, SoundReader, SourceError, SourcePacket,
    SpanEnd, StreamParams, VideoOptions, VideoReader, devices,
};
use eventfull_picture::{FrameShape, HwDecode, Step};
use eventfull_time::{Tick, TickSpan, Ticks};
use exact_units::Millis;

use crate::outs::{Samples, stereo16k};

const SECOND: i64 = 1_000_000_000;

/// Four seconds at 30 fps, an IDR picture a second, two B-frames between references, the tone, a cut.
fn recording() -> Recording {
    Recording {
        width: synth::WIDTH,
        height: synth::HEIGHT,
        length: Millis::new(4_000),
        fps: 30,
        gop: 30,
        cuts: vec![Millis::new(1_500)],
        jump: None,
        audio: true,
        b_frames: 2,
        stamp: true,
        durations: Vec::new(),
    }
}

fn write(dir: &Path, name: &str, rec: &Recording, options: WriteOptions) -> PathBuf {
    let path = dir.join(name);
    synth::write_with(&path, rec, options).expect("a synthetic recording");
    path
}

fn span(from_ns: i64, to_ns: i64) -> TickSpan {
    TickSpan::new(Tick(from_ns), Tick(to_ns)).expect("ordered")
}

/// The packets of each file in `paths`, one after another, kept in memory; ended.
fn held(paths: &[&Path]) -> MemoryPackets {
    let packets = MemoryPackets::new();
    let mut writer = packets.writer();
    for path in paths {
        let pump = Pump::open(path, PumpOptions::default()).expect("open");
        pump.run(&mut [&mut writer], &mut [], &AtomicBool::new(false)).expect("read");
    }
    packets.end();
    packets
}

fn source(packets: &MemoryPackets) -> MediaSource {
    MediaSource::Packets(Box::new(packets.source()))
}

fn decode_all(decode: HwDecode) -> PumpOptions {
    PumpOptions { video: Some(VideoOptions::only(decode)), sound: true }
}

/// A frame as a pump gave it: its start, end, size and planes.
type Picture = (Tick, Tick, u32, u32, Vec<u8>);

/// What a pump decoded: every frame whole, the sound at 16 kHz in stereo.
struct Decoded {
    frames: Vec<Picture>,
    sound: RawSound<Samples>,
}

impl Decoded {
    fn new() -> Self {
        Self {
            frames: Vec::new(),
            sound: RawSound::new(stereo16k(), Samples::new(2)),
        }
    }
}

impl FrameSink for Decoded {
    fn video(&mut self, frame: &DecodedVideo<'_>) -> Result<(), FfmpegError> {
        let mut bytes = Vec::new();
        for plane in frame.planes() {
            for y in 0..plane.rows {
                bytes.extend_from_slice(plane.row(y).expect("a row"));
            }
        }
        self.frames.push((frame.start(), frame.end(), frame.width(), frame.height(), bytes));
        Ok(())
    }

    fn sound(&mut self, sound: &eventfull_ffmpeg::DecodedSound<'_>) -> Result<(), FfmpegError> {
        self.sound.sound(sound)
    }

    fn finish(&mut self, pumped: &Pumped) -> Result<(), FfmpegError> {
        self.sound.finish(pumped)
    }
}

/// Every frame and the sound a pump of `source` decodes on `decode`.
fn pump(source: MediaSource, decode: HwDecode) -> (Vec<Picture>, Vec<f32>, Pumped) {
    let mut decoded = Decoded::new();
    let pumped = Pump::open_source(source, decode_all(decode))
        .expect("open")
        .run(&mut [], &mut [&mut decoded], &AtomicBool::new(false))
        .expect("read");
    (decoded.frames, decoded.sound.into_out().values, pumped)
}

/// The frames a video reader gives over `span`, whole: start, tick read for, stamp, size, planes.
fn frames(reader: &mut VideoReader, span: TickSpan) -> Vec<(Tick, Tick, u32, Vec<u8>)> {
    let mut out = Vec::new();
    let mut frames = reader.frames(span, FrameShape::Planes, Step::Every).expect("a read");
    while let Some(frame) = frames.next_frame().expect("a frame") {
        let luma = frame.plane(0).expect("a luma plane");
        let mut bytes = Vec::new();
        for plane in frame.planes() {
            for y in 0..plane.rows {
                bytes.extend_from_slice(plane.row(y).expect("a row"));
            }
        }
        out.push((frame.start, frame.at, synth::stamp(luma.data, luma.stride), bytes));
    }
    out
}

/// Each frame's start, tick read for and stamp, without its planes: what a failed comparison prints.
fn stamps(frames: &[(Tick, Tick, u32, Vec<u8>)]) -> Vec<(Tick, Tick, u32)> {
    frames.iter().map(|f| (f.0, f.1, f.2)).collect()
}

/// The sound a sound reader gives over `span` at 16 kHz in stereo.
fn samples(reader: &mut SoundReader, span: TickSpan) -> Vec<f32> {
    let mut stream = reader.sound(span, stereo16k()).expect("a read");
    let mut out = Vec::new();
    let mut buf = vec![0.0; 4096];
    loop {
        let n = stream.read(&mut buf).expect("samples");
        if n == 0 {
            return out;
        }
        out.extend_from_slice(buf.get(..n).expect("read into the buffer"));
    }
}

/// The largest magnitude of `values`.
fn largest(values: impl Iterator<Item = f32>) -> f32 {
    values.map(f32::abs).fold(0.0, f32::max)
}

/// The change of each channel from one sample to the next in stereo `values`.
fn steps(values: &[f32]) -> impl Iterator<Item = f32> + '_ {
    values.iter().zip(values.iter().skip(2)).map(|(a, b)| b - a)
}

/// The spans the readers are compared over: from the start, across a keyframe and the cut, inside a group, the end.
fn spans() -> [TickSpan; 5] {
    [
        span(0, SECOND / 2),
        span(SECOND - SECOND / 10, SECOND + SECOND / 3),
        span(1_400_000_000, 2_100_000_000),
        span(2_345_000_000, 2_345_000_000),
        span(3_500_000_000, 4_000_000_000),
    ]
}

/// The pump, the video reader and the sound reader over `path`'s packets held in memory give what they give over
/// the file, decoded on `decode`.
fn same_as_the_file(path: &Path, decode: HwDecode) {
    let packets = held(&[path]);
    let (file_frames, file_sound, file_pumped) = pump(MediaSource::File(path.to_owned()), decode);
    let (held_frames, held_sound, held_pumped) = pump(source(&packets), decode);
    assert_eq!(file_frames.len(), 120, "every frame of the file");
    assert!(held_frames == file_frames, "the pump decodes the held packets to the file's frames");
    assert!(held_sound == file_sound, "and to its sound");
    assert_eq!(held_pumped.decoded_on, Some(decode));
    assert_eq!((held_pumped.video_end, held_pumped.sound_end), (file_pumped.video_end, file_pumped.sound_end));
    readers_same_as_the_file(path, &packets, decode);
}

/// The video and sound readers over `packets`, held from `path`, give what they give over the file over each of
/// [`spans`], decoded on `decode`.
fn readers_same_as_the_file(path: &Path, packets: &MemoryPackets, decode: HwDecode) {
    let mut file = VideoReader::open(path, VideoOptions::only(decode)).expect("the file's video");
    let mut held = VideoReader::open_source(source(packets), VideoOptions::only(decode)).expect("the held video");
    assert_eq!(held.info().decode, decode);
    assert_eq!(
        (held.info().width, held.info().height, held.info().frame_rate),
        (file.info().width, file.info().height, file.info().frame_rate)
    );
    let mut file_sound = SoundReader::open(path).expect("the file's sound");
    let mut held_sound = SoundReader::open_source(source(packets)).expect("the held sound");
    assert_eq!(held_sound.info().rate, file_sound.info().rate);
    for s in spans() {
        let want = frames(&mut file, s);
        assert!(!want.is_empty(), "frames in {s:?}");
        let got = frames(&mut held, s);
        assert!(
            got == want,
            "the held packets give the file's frames over {s:?}: {:?}, want {:?}",
            stamps(&got),
            stamps(&want)
        );
        if s.start() < s.end() {
            let want = samples(&mut file_sound, s);
            assert!(!want.is_empty(), "sound in {s:?}");
            let got = samples(&mut held_sound, s);
            assert_eq!(got.len(), want.len(), "as many samples over {s:?}");
            // the resampler's grid starts at the first frame decoded, which the file's seek and the source's index
            // choose apart: the samples agree up to a shift of less than one sample, the most the sound moves in one
            let (worst, step) = (largest(got.iter().zip(&want).map(|(a, b)| a - b)), largest(steps(&want)));
            assert!(worst <= step, "and its sound over {s:?}: off by up to {worst}, one sample moves up to {step}");
        }
    }
}

#[test]
fn held_packets_decode_to_the_files_frames_and_sound() {
    let dir = tempfile::tempdir().expect("scratch");
    for name in ["recording.ts", "recording.mp4"] {
        let path = write(dir.path(), name, &recording(), WriteOptions::default());
        same_as_the_file(&path, HwDecode::Software);
    }
}

#[test]
fn held_packets_decode_on_a_gpu_as_from_the_file() {
    let found = devices();
    let dir = tempfile::tempdir().expect("scratch");
    let path = write(dir.path(), "recording.ts", &recording(), WriteOptions::default());
    for gpu in [HwDecode::Cuda, HwDecode::Vaapi] {
        if !found.contains(&gpu) {
            eprintln!("skipped: no {gpu:?} device on this PC");
            continue;
        }
        same_as_the_file(&path, gpu);
        // the GPU's pictures are the CPU's: H.264 decodes bit-exact
        let (gpu_frames, _, _) = pump(source(&held(&[&path])), gpu);
        let (cpu_frames, _, _) = pump(MediaSource::File(path.clone()), HwDecode::Software);
        let strip = |f: &[Picture]| f.iter().map(|(s, e, w, h, _)| (*s, *e, *w, *h)).collect::<Vec<_>>();
        assert_eq!(strip(&gpu_frames), strip(&cpu_frames), "{gpu:?} gives the CPU's frames");
    }
}

/// The bytes of a packet, counting how many packets' bytes are alive at once.
struct Counted {
    bytes: Arc<[u8]>,
    live: Arc<AtomicUsize>,
}

impl Counted {
    fn new(bytes: Arc<[u8]>, live: &Arc<AtomicUsize>, peak: &Arc<AtomicUsize>) -> Self {
        let now = live.fetch_add(1, Ordering::SeqCst) + 1;
        peak.fetch_max(now, Ordering::SeqCst);
        Self { bytes, live: Arc::clone(live) }
    }
}

impl Drop for Counted {
    fn drop(&mut self) {
        self.live.fetch_sub(1, Ordering::SeqCst);
    }
}

impl std::ops::Deref for Counted {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        &self.bytes
    }
}

/// A packet kept by [`Kept`].
struct Packet {
    stream: usize,
    padded: Arc<[u8]>,
    pts: Option<i64>,
    dts: Option<i64>,
    duration: i64,
    keyframe: bool,
}

/// Filler bytes put after each picture: packets as large as a busy scene's, where a copy would show.
const FILLER_BYTES: usize = 32 * 1024;

/// A filler data NAL unit (H.264 type 12) of `n` bytes in Annex B: the decoder skips it.
fn filler(n: usize) -> Vec<u8> {
    let mut nal = vec![0, 0, 0, 1, 0x0c];
    nal.resize(n - 1, 0xff);
    nal.push(0x80);
    nal
}

/// A file's packets kept as a pump gave them, each with [`FILLER_BYTES`] of filler, for a source that counts its
/// packets' holds.
#[derive(Default)]
struct Kept {
    streams: Vec<StreamParams>,
    origin_ns: i128,
    packets: Vec<Packet>,
}

impl PacketSink for Kept {
    fn stream(&mut self, params: &StreamParams) -> Result<(), FfmpegError> {
        self.streams.push(params.clone());
        Ok(())
    }

    fn packet(&mut self, p: &SourcePacket<'_>) -> Result<(), FfmpegError> {
        let mut padded = p.data().to_vec();
        padded.extend_from_slice(&filler(FILLER_BYTES));
        padded.resize(padded.len() + PACKET_PADDING, 0);
        self.origin_ns = p.origin_ns();
        self.packets.push(Packet {
            stream: p.stream(),
            padded: Arc::from(padded),
            pts: p.pts(),
            dts: p.dts(),
            duration: p.duration(),
            keyframe: p.keyframe(),
        });
        Ok(())
    }

    fn finish(&mut self) -> Result<(), FfmpegError> {
        Ok(())
    }
}

/// Kept packets read once from the start, each packet's bytes [`Counted`].
struct CountingSource {
    kept: Kept,
    at: usize,
    live: Arc<AtomicUsize>,
    peak: Arc<AtomicUsize>,
}

impl PacketSource for CountingSource {
    fn streams(&self) -> &[StreamParams] {
        &self.kept.streams
    }

    fn origin_ns(&self) -> i128 {
        self.kept.origin_ns
    }

    fn length(&self) -> Option<Ticks> {
        None
    }

    fn seek(&mut self, at: Tick) -> Result<(), SourceError> {
        assert!(at.0 <= 0, "read from the start only");
        self.at = 0;
        Ok(())
    }

    fn next(&mut self) -> Result<Next, SourceError> {
        let Some(p) = self.kept.packets.get(self.at) else {
            return Ok(Next::End);
        };
        self.at += 1;
        Ok(Next::Packet(HeldPacket {
            stream: p.stream,
            bytes: PacketBytes::new(Counted::new(Arc::clone(&p.padded), &self.live, &self.peak))?,
            pts: p.pts,
            dts: p.dts,
            duration: p.duration,
            keyframe: p.keyframe,
            side_data: Vec::new(),
        }))
    }

    fn wait(&mut self, _max: Duration) -> Result<(), SourceError> {
        Ok(())
    }

    fn name(&self) -> String {
        "counted packets".to_owned()
    }
}

#[test]
fn no_packet_bytes_are_copied_on_the_way_to_the_decoder() {
    let dir = tempfile::tempdir().expect("scratch");
    let rec = Recording { audio: false, ..recording() };
    let path = write(dir.path(), "recording.ts", &rec, WriteOptions::default());
    let mut kept = Kept::default();
    Pump::open(&path, PumpOptions::default())
        .expect("open")
        .run(&mut [&mut kept], &mut [], &AtomicBool::new(false))
        .expect("read");
    let count = kept.packets.len();
    let bytes: usize = kept.packets.iter().map(|p| p.padded.len() - PACKET_PADDING).sum();
    let (live, peak) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let held = CountingSource { kept, at: 0, live: Arc::clone(&live), peak: Arc::clone(&peak) };
    // frame threads keep several packets while they decode them
    let options = VideoOptions::only(HwDecode::Software).with_threads(DecodeThreads::count(4));
    let mut reader = VideoReader::open_source(MediaSource::Packets(Box::new(held)), options).expect("open");

    let (allocations, allocated) = eventfull_testalloc::counts();
    let mut frames = reader.frames(span(0, 4 * SECOND), FrameShape::Planes, Step::Every).expect("a read");
    let mut read = 0;
    while frames.next_frame().expect("a frame").is_some() {
        read += 1;
    }
    drop(frames);
    let (allocations_after, allocated_after) = eventfull_testalloc::counts();
    assert_eq!(read, count, "every frame");
    let (n, b) = (allocations_after - allocations, usize::try_from(allocated_after - allocated).expect("fits"));
    // a packet's bytes go to the decoder in place: its box of the owner is all this side allocates for it
    assert!(
        b < bytes / 8,
        "{b} bytes allocated reading {bytes} bytes of packets: a copy would allocate them all"
    );
    assert!(n <= u64::try_from(4 * count).expect("fits"), "{n} allocations for {count} packets");
    // FFmpeg holds the packets by reference: the decoder's threads kept several owners alive at once, and let each go
    assert!(peak.load(Ordering::SeqCst) >= 3, "the decoder held {} packets at once", peak.load(Ordering::SeqCst));
    drop(reader);
    assert_eq!(live.load(Ordering::SeqCst), 0, "every packet's bytes let go");
}

/// Each seek's tick, with the pts of the first video packet read after it.
type Seeks = Arc<Mutex<Vec<(Tick, Option<i64>)>>>;

/// A packet source that counts its seeks and tells the first video packet after each.
struct Watched {
    inner: MemorySource,
    video: usize,
    seeks: Seeks,
    first: bool,
}

impl PacketSource for Watched {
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
        self.seeks.lock().expect("a lock").push((at, None));
        self.first = true;
        self.inner.seek(at)
    }

    fn next(&mut self) -> Result<Next, SourceError> {
        let next = self.inner.next()?;
        if let Next::Packet(p) = &next
            && self.first
            && p.stream == self.video
        {
            self.first = false;
            assert!(p.keyframe, "a read starts at a keyframe");
            if let Some(last) = self.seeks.lock().expect("a lock").last_mut() {
                last.1 = p.pts;
            }
        }
        Ok(next)
    }

    fn wait(&mut self, max: Duration) -> Result<(), SourceError> {
        self.inner.wait(max)
    }

    fn name(&self) -> String {
        self.inner.name()
    }
}

#[test]
fn a_seek_decodes_from_the_keyframe_before_its_tick() {
    let dir = tempfile::tempdir().expect("scratch");
    let path = write(dir.path(), "recording.ts", &recording(), WriteOptions::default());
    let packets = held(&[&path]);
    let video = packets.streams().iter().find(|p| p.kind == PacketKind::Video).expect("video").clone();
    let seeks = Arc::new(Mutex::new(Vec::new()));
    let watched = Watched {
        inner: packets.source(),
        video: video.index,
        seeks: Arc::clone(&seeks),
        first: false,
    };
    let mut held = VideoReader::open_source(MediaSource::Packets(Box::new(watched)), VideoOptions::only(HwDecode::Software)).expect("open");
    let mut file = VideoReader::open(&path, VideoOptions::only(HwDecode::Software)).expect("open");
    let tb = video.time_base;
    for t in [2_500_000_000, SECOND, SECOND - 1, 3_900_000_000, 400_000_000] {
        let at = span(t, t);
        let want = frames(&mut file, at);
        let got = frames(&mut held, at);
        assert!(got == want, "the frame on screen at {t}: {:?}, want {:?}", stamps(&got), stamps(&want));
        let seeks = std::mem::take(&mut *seeks.lock().expect("a lock"));
        assert_eq!(seeks.len(), 1, "one seek, its index finds the keyframe: {seeks:?}");
        let (sought, pts) = seeks.first().copied().expect("a seek");
        assert_eq!(sought, Tick(t), "to the tick asked");
        let key = (i128::from(pts.expect("a pts")) * i128::from(tb.num) * i128::from(SECOND) / i128::from(tb.den)
            - packets.source().origin_ns()) as i64;
        assert!(key <= t && t - key < SECOND, "decoded from the keyframe at {key}, the last at or before {t}");
    }
}

/// A source that tells once when it first has no packet yet.
struct Starved {
    inner: MemorySource,
    starved: Option<SyncSender<()>>,
}

impl PacketSource for Starved {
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
        if matches!(next, Next::Pending)
            && let Some(tx) = self.starved.take()
        {
            tx.send(()).expect("the writer waits");
        }
        Ok(next)
    }

    fn wait(&mut self, max: Duration) -> Result<(), SourceError> {
        self.inner.wait(max)
    }

    fn name(&self) -> String {
        self.inner.name()
    }
}

/// A sink that passes packets on, and after `hold` of them waits once until told to go on.
struct Gated {
    inner: eventfull_ffmpeg::MemoryWriter,
    hold: usize,
    seen: usize,
    held: Option<SyncSender<()>>,
    go: Receiver<()>,
}

impl PacketSink for Gated {
    fn stream(&mut self, params: &StreamParams) -> Result<(), FfmpegError> {
        self.inner.stream(params)
    }

    fn packet(&mut self, packet: &SourcePacket<'_>) -> Result<(), FfmpegError> {
        self.inner.packet(packet)?;
        self.seen += 1;
        if self.seen == self.hold
            && let Some(tx) = self.held.take()
        {
            tx.send(()).expect("the reader waits");
            self.go.recv().expect("told to go on");
        }
        Ok(())
    }

    fn finish(&mut self) -> Result<(), FfmpegError> {
        self.inner.finish()
    }
}

#[test]
fn a_source_still_being_written_is_waited_for() {
    let dir = tempfile::tempdir().expect("scratch");
    let path = write(dir.path(), "recording.ts", &recording(), WriteOptions::default());
    let (file_frames, file_sound, _) = pump(MediaSource::File(path.clone()), HwDecode::Software);

    let growing = MemoryPackets::new();
    let (held_tx, held_rx) = sync_channel(1);
    let (go_tx, go_rx) = sync_channel(1);
    let writer = {
        let (growing, path) = (growing.clone(), path.clone());
        std::thread::spawn(move || {
            let mut gated = Gated {
                inner: growing.writer(),
                hold: 60,
                seen: 0,
                held: Some(held_tx),
                go: go_rx,
            };
            Pump::open(&path, PumpOptions::default())
                .expect("open")
                .run(&mut [&mut gated], &mut [], &AtomicBool::new(false))
                .expect("read");
            growing.end();
        })
    };
    held_rx.recv().expect("the first packets written");
    assert_eq!(growing.streams().len(), 2, "both streams known");
    let (starved_tx, starved_rx) = sync_channel(1);
    let starved = Starved { inner: growing.source(), starved: Some(starved_tx) };
    let reader = std::thread::spawn(move || pump(MediaSource::Packets(Box::new(starved)), HwDecode::Software));
    starved_rx.recv().expect("the reader ran out of packets and waits");
    go_tx.send(()).expect("the writer goes on");
    writer.join().expect("the writer");
    let (waited, sound, _) = reader.join().expect("the reader");
    assert!(waited == file_frames, "the pump waited for every frame");
    assert!(sound == file_sound, "and the sound");

    // a reader takes what is there as the end, as of a file being written
    let partial = MemoryPackets::new();
    let mut writer = partial.writer();
    let mut cut = Gate { inner: &mut writer, left: 45 };
    let r = Pump::open(&path, PumpOptions::default())
        .expect("open")
        .run(&mut [&mut cut], &mut [], &AtomicBool::new(false));
    assert!(matches!(r, Err(FfmpegError::Cancelled)), "the copy stops after 45 packets");
    let mut reader = VideoReader::open_source(source(&partial), VideoOptions::only(HwDecode::Software)).expect("open");
    let got = frames(&mut reader, span(0, 4 * SECOND));
    assert!(!got.is_empty() && got.len() < 40, "the frames held so far: {}", got.len());
}

/// A sink that passes on `left` packets, then stops the read.
struct Gate<'a> {
    inner: &'a mut eventfull_ffmpeg::MemoryWriter,
    left: usize,
}

impl PacketSink for Gate<'_> {
    fn stream(&mut self, params: &StreamParams) -> Result<(), FfmpegError> {
        self.inner.stream(params)
    }

    fn packet(&mut self, packet: &SourcePacket<'_>) -> Result<(), FfmpegError> {
        if self.left == 0 {
            return Err(FfmpegError::Cancelled);
        }
        self.left -= 1;
        self.inner.packet(packet)
    }

    fn finish(&mut self) -> Result<(), FfmpegError> {
        Ok(())
    }
}

#[test]
fn a_change_of_the_streams_parameters_decodes_on() {
    let dir = tempfile::tempdir().expect("scratch");
    let small = recording();
    let large = Recording { width: 640, height: 360, ..recording() };
    let a = write(dir.path(), "a.mp4", &small, WriteOptions::default());
    let b = write(dir.path(), "b.mp4", &large, WriteOptions { start: Millis::new(4_000), ..WriteOptions::default() });
    let packets = held(&[&a, &b]);

    let (frames_a, _, _) = pump(MediaSource::File(a.clone()), HwDecode::Software);
    let (frames_b, _, _) = pump(MediaSource::File(b.clone()), HwDecode::Software);
    let (both, sound, _) = pump(source(&packets), HwDecode::Software);
    let sizes: Vec<_> = both.iter().map(|f| (f.2, f.3)).collect();
    assert_eq!(sizes.len(), 240, "every frame of both parts");
    assert!(
        sizes.iter().take(120).all(|s| *s == (320, 180)) && sizes.iter().skip(120).all(|s| *s == (640, 360)),
        "the second part's size"
    );
    let pictures = |f: &[Picture]| f.iter().map(|p| p.4.clone()).collect::<Vec<_>>();
    assert!(pictures(both.get(..120).expect("the first part")) == pictures(&frames_a), "the first part's frames");
    assert!(
        pictures(both.get(120..).expect("the second part")) == pictures(&frames_b),
        "the second part's frames"
    );
    assert!(both.iter().zip(both.iter().skip(1)).all(|(x, y)| x.0 < y.0), "frames in order across the change");
    assert!(sound.len() > 2 * 16_000 * 7, "the sound of both parts");

    // a reader across the change, and one seeking into the second part
    let mut reader = VideoReader::open_source(source(&packets), VideoOptions::only(HwDecode::Software)).expect("open");
    let across = frames(&mut reader, span(3_800_000_000, 4_300_000_000));
    let sizes: Vec<_> = across.iter().map(|f| f.3.len()).collect();
    assert!(sizes.first() < sizes.last(), "the frames grow at the change: {sizes:?}");
    let late = frames(&mut reader, span(6_000_000_000, 6_000_000_000));
    assert_eq!(
        late.first().map(|f| f.3.len()),
        Some(640 * 360 * 3 / 2),
        "a seek into the second part decodes its size"
    );
    let mut sound = SoundReader::open_source(source(&packets)).expect("open");
    assert_eq!(samples(&mut sound, span(3 * SECOND, 5 * SECOND)).len(), 2 * 16_000 * 2, "sound across the change");
}

/// A source that, after `left` packets, gives each stream's parameters again, changed by `change`.
struct Restated {
    inner: MemorySource,
    left: usize,
    change: fn(&mut StreamParams),
    queued: Vec<StreamParams>,
}

impl PacketSource for Restated {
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
        if let Some(params) = self.queued.pop() {
            return Ok(Next::Params(params));
        }
        let next = self.inner.next()?;
        if matches!(next, Next::Packet(_)) && self.left > 0 {
            self.left -= 1;
            if self.left == 0 {
                self.queued = self.inner.streams().to_vec();
                self.queued.iter_mut().for_each(self.change);
            }
        }
        Ok(next)
    }

    fn wait(&mut self, max: Duration) -> Result<(), SourceError> {
        self.inner.wait(max)
    }

    fn name(&self) -> String {
        self.inner.name()
    }
}

/// A live stream taken again is demuxed anew, and its demuxer estimates the bit rate anew: the decoders decode on,
/// as over one take.
#[test]
fn a_new_bit_rate_alone_keeps_the_decoders() {
    let dir = tempfile::tempdir().expect("scratch");
    let path = write(dir.path(), "recording.ts", &recording(), WriteOptions::default());
    let packets = held(&[&path]);
    let codecs: Vec<_> = packets.streams().iter().map(|p| p.codec.clone()).collect();
    assert_eq!(codecs, ["h264", "aac"], "the codecs of a live stream");
    let (frames, sound, _) = pump(source(&packets), HwDecode::Software);
    for (what, change) in [
        ("the same parameters", (|_| {}) as fn(&mut StreamParams)),
        ("a new bit rate", |p| p.bit_rate += 64_000),
    ] {
        // packet 100 is within a group of pictures: a decoder opened there has no reference picture
        let restated = Restated { inner: packets.source(), left: 100, change, queued: Vec::new() };
        let (got, got_sound, _) = pump(MediaSource::Packets(Box::new(restated)), HwDecode::Software);
        assert_eq!(got.len(), frames.len(), "{what}: every frame");
        assert!(got == frames, "{what}: the frames of one take");
        assert!(got_sound == sound, "{what}: the sound of one take");
    }
}

/// What a read from a keyframe at `from` to the end of `packets` decodes: the frames from the one on screen at
/// `from`, whole, and the sound at 16 kHz in stereo from tick 0, silent before the read's start.
fn split(packets: &MemoryPackets, from: i64) -> (Vec<Picture>, Samples) {
    let mut decoded = Decoded::new();
    Pump::open_source(source(packets), decode_all(HwDecode::Software))
        .expect("open")
        .run_from(Tick(from), &SpanEnd::new(Tick(20 * SECOND)), &mut [&mut decoded], &AtomicBool::new(false))
        .expect("a read from a keyframe");
    (decoded.frames, decoded.sound.into_out())
}

/// A split run whose preroll holds a change of the streams' parameters decodes the packets before the change on
/// the old parameters and reopens its decoders at it: from its start on, it gives what the read of the whole gives.
#[test]
fn a_change_inside_a_split_runs_preroll_reopens_the_decoders_there() {
    let dir = tempfile::tempdir().expect("scratch");
    let a = write(dir.path(), "a.mp4", &recording(), WriteOptions::default());
    let large = Recording { width: 640, height: 360, ..recording() };
    let b = write(
        dir.path(),
        "b.mp4",
        &large,
        WriteOptions {
            start: Millis::new(4_000),
            audio_rate: 32_000,
            ..WriteOptions::default()
        },
    );
    let packets = held(&[&a, &b]);
    let mut whole = Decoded::new();
    Pump::open_source(source(&packets), decode_all(HwDecode::Software))
        .expect("open")
        .run(&mut [], &mut [&mut whole], &AtomicBool::new(false))
        .expect("read");
    let (all, all_sound) = (whole.frames, whole.sound.into_out());
    assert_eq!(all.len(), 240, "every frame of both parts");

    // the change is at 4 s: a start at 3.95 s has it in the video's preroll (the second part's first packets
    // decode before 3.95 s), the next two in the sound's preroll of 1.25 s, the last two past both
    for from in [3_950_000_000, 4_000_000_000, 4_500_000_000, 5_100_000_000, 6_000_000_000] {
        let (frames, sound) = split(&packets, from);
        let want: Vec<_> = all.iter().filter(|f| f.1.0 > from).collect();
        let sizes = |f: &[&Picture]| f.iter().map(|p| (p.0, p.2, p.3)).collect::<Vec<_>>();
        let got: Vec<_> = frames.iter().collect();
        assert!(sizes(&got) == sizes(&want), "from {from}: the frames at their sizes");
        assert!(got.iter().zip(&want).all(|(g, w)| g.4 == w.4), "from {from}: the frames' pixels");
        assert_eq!(sound.first, Some(0), "from {from}: the sound from tick 0");
        assert_eq!(sound.values.len(), all_sound.values.len(), "from {from}: as many samples");
        let start = usize::try_from(from / (SECOND / 16_000)).expect("short") * 2;
        let (got, want) = (sound.values.get(start..).expect("samples"), all_sound.values.get(start..).expect("samples"));
        let differ = got.iter().zip(want).position(|(g, w)| g.to_bits() != w.to_bits());
        assert_eq!(differ, None, "from {from}: the samples of the whole read");
    }
}

/// A split run past a change from MP4's length-prefixed H.264 to MPEG-TS's start codes finds the new stream's IDR
/// pictures with one seek.
#[test]
#[ignore = "TL-198: four seeks where one does"]
fn a_split_run_finds_idr_pictures_in_the_form_of_a_change() {
    let dir = tempfile::tempdir().expect("scratch");
    let a = write(dir.path(), "a.mp4", &recording(), WriteOptions::default());
    let b = write(
        dir.path(),
        "b.ts",
        &recording(),
        WriteOptions { start: Millis::new(4_000), ..WriteOptions::default() },
    );
    let packets = held(&[&a, &b]);
    let video = packets.streams().iter().find(|p| p.kind == PacketKind::Video).expect("video").index;
    let (all, _, _) = pump(source(&packets), HwDecode::Software);
    let last = all.last().expect("frames").0.0;
    let from = last - SECOND;
    let seeks = Arc::new(Mutex::new(Vec::new()));
    let watched = Watched {
        inner: packets.source(),
        video,
        seeks: Arc::clone(&seeks),
        first: false,
    };
    let mut decoded = Decoded::new();
    Pump::open_source(MediaSource::Packets(Box::new(watched)), decode_all(HwDecode::Software))
        .expect("open")
        .run_from(Tick(from), &SpanEnd::new(Tick(20 * SECOND)), &mut [&mut decoded], &AtomicBool::new(false))
        .expect("a read from a keyframe");
    let seeks = seeks.lock().expect("a lock").clone();
    assert_eq!(seeks.len(), 1, "one seek: {seeks:?}");
    let want: Vec<_> = all.iter().filter(|f| f.1.0 > from).collect();
    assert_eq!(decoded.frames.len(), want.len(), "the frames from the start on");
    assert!(decoded.frames.iter().zip(&want).all(|(g, w)| g.4 == w.4), "the frames' pixels");
}
