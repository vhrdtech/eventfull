//! A file written from packets a caller holds, copied as they are: MP4 and MPEG-TS demux to the packets they were
//! written from and ffprobe reads them; a span starts at the keyframe before it; a source still being written is
//! followed to its end; timestamps that go back are refused, naming the packet; a change of a stream's setup goes
//! into MPEG-TS and is refused by MP4; no packet's bytes are copied on the way to the muxer.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use eventfull_ffmpeg::synth::{self, Recording, WriteOptions};
use eventfull_ffmpeg::{
    Copied, CopyOptions, CopyStart, CopyStreams, DecodedVideo, FfmpegError, FrameSink, FrameType, HeldPacket, MemoryPackets, MemorySource,
    MemoryWriter, Next, PACKET_PADDING, PacketBytes, PacketKind, PacketMux, PacketSink, PacketSource, PacketsError, Pump, PumpOptions,
    Pumped, SourceError, SourcePacket, StreamParams, VideoOptions,
};
use eventfull_picture::HwDecode;
use eventfull_time::{Tick, Ticks};
use exact_units::Millis;

use crate::packets::{Collect, Seen};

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

/// Every packet of the file at `path` and its streams' parameters, as a pump gives them.
fn demux(path: &Path) -> Collect {
    let mut collect = Collect::default();
    let pump = Pump::open(path, PumpOptions::default()).expect("open");
    pump.run(&mut [&mut collect], &mut [], &AtomicBool::new(false)).expect("read");
    collect
}

/// A packet on the media clock: where it shows and is decoded, ns, and what it holds.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Timed {
    start: Option<i64>,
    decoded: Option<i64>,
    keyframe: bool,
    frame_type: FrameType,
}

/// A stream's packets in decode order: on the media clock, with their bytes.
type Packets = Vec<(Timed, Vec<u8>)>;

/// Each stream's packets in decode order, video first: on the media clock, with their bytes.
fn streams(collect: &Collect) -> Vec<(PacketKind, Packets)> {
    let mut out: Vec<(PacketKind, Packets)> = Vec::new();
    for p in &collect.packets {
        let timed = timed(collect, p);
        match out.iter_mut().find(|(kind, _)| *kind == p.kind) {
            Some((_, list)) => list.push((timed, p.data.clone())),
            None => out.push((p.kind, vec![(timed, p.data.clone())])),
        }
    }
    out.sort_by_key(|(kind, _)| *kind != PacketKind::Video);
    out
}

fn timed(collect: &Collect, p: &Seen) -> Timed {
    let tb = collect
        .streams
        .iter()
        .rev()
        .find(|(_, s)| s.index == p.stream)
        .map(|(_, s)| s.time_base)
        .expect("parameters");
    let ns = |ts: i64| i64::try_from(i128::from(ts) * i128::from(tb.num) * 1_000_000_000 / i128::from(tb.den)).expect("fits");
    let decoded = match (p.start, p.pts, p.dts) {
        (Some(start), Some(pts), Some(dts)) => Some(start.0 - (ns(pts) - ns(dts))),
        _ => None,
    };
    Timed {
        start: p.start.map(|t| t.0),
        decoded,
        keyframe: p.keyframe,
        frame_type: p.frame_type,
    }
}

/// ffprobe reads the file at `path` without an error: the packets it counts in each stream, by the stream's index.
///
/// The flat form names each value by its section: FFmpeg 9 also lists an MPEG-TS program's streams, under
/// `programs.`, which are left out.
fn ffprobe(path: &Path) -> Vec<u64> {
    let out = Command::new("ffprobe")
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .args([
            "-v",
            "error",
            "-count_packets",
            "-show_entries",
            "stream=nb_read_packets",
            "-of",
            "flat",
        ])
        .arg(path)
        .output()
        .expect("ffprobe missing: it comes with FFmpeg's tools");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success() && stderr.is_empty(), "ffprobe reads {}: {stderr}", path.display());
    let stdout = String::from_utf8_lossy(&out.stdout);
    let counts: Vec<u64> = stdout
        .lines()
        .filter_map(|l| l.strip_prefix("streams.stream."))
        .filter_map(|l| l.split_once(".nb_read_packets="))
        .map(|(_, n)| n.trim_matches('"').parse().expect("a count"))
        .collect();
    assert!(!counts.is_empty(), "ffprobe counts the streams of {}: {stdout}", path.display());
    counts
}

/// Copy `packets` into `path` as `options` say.
fn copy(packets: &MemoryPackets, path: &Path, options: &CopyOptions) -> Result<Copied, FfmpegError> {
    PacketMux::copy(&mut packets.source(), path, options, &AtomicBool::new(false))
}

/// Each frame's stamp, as a pump decodes the file at `path`.
fn stamps(path: &Path) -> Vec<u32> {
    struct Stamps(Vec<u32>);
    impl FrameSink for Stamps {
        fn video(&mut self, frame: &DecodedVideo<'_>) -> Result<(), FfmpegError> {
            let luma = frame.planes().into_iter().next().expect("a luma plane");
            let mut bytes = Vec::new();
            for y in 0..luma.rows {
                bytes.extend_from_slice(luma.row(y).expect("a row"));
            }
            self.0.push(synth::stamp(&bytes, luma.row(0).expect("a row").len()));
            Ok(())
        }

        fn finish(&mut self, _pumped: &Pumped) -> Result<(), FfmpegError> {
            Ok(())
        }
    }
    let mut stamps = Stamps(Vec::new());
    let options = PumpOptions {
        video: Some(VideoOptions::only(HwDecode::Software)),
        sound: false,
    };
    Pump::open(path, options)
        .expect("open")
        .run(&mut [], &mut [&mut stamps], &AtomicBool::new(false))
        .expect("decode");
    stamps.0
}

#[test]
fn packets_muxed_into_mp4_and_ts_demux_to_the_same_packets() {
    let dir = tempfile::tempdir().expect("scratch");
    for ext in ["mp4", "ts"] {
        let source = write(dir.path(), &format!("source.{ext}"), &recording(), WriteOptions::default());
        let packets = held(&[&source]);
        for start in [CopyStart::Kept, CopyStart::Zero] {
            let copied_path = dir.path().join(format!("copy-{start:?}.{ext}"));
            let copied = copy(&packets, &copied_path, &CopyOptions { start, ..CopyOptions::default() }).expect("copied");
            assert_eq!(copied.packets, packets.len() as u64, "{ext} {start:?}: every packet");
            let (want, got) = (streams(&demux(&source)), streams(&demux(&copied_path)));
            assert_eq!(got.len(), 2, "{ext}: video and sound");
            for ((kind, want), (got_kind, got)) in want.iter().zip(&got) {
                assert_eq!(kind, got_kind);
                assert_eq!(got.len(), want.len(), "{ext} {start:?} {kind:?}: the packets");
                let times = |l: &[(Timed, Vec<u8>)]| l.iter().map(|p| p.0.clone()).collect::<Vec<_>>();
                assert_eq!(times(got), times(want), "{ext} {start:?} {kind:?}: their times and types");
                assert!(got.iter().zip(want).all(|(g, w)| g.1 == w.1), "{ext} {start:?} {kind:?}: their bytes");
            }
            let counts = ffprobe(&copied_path);
            assert_eq!(
                counts.iter().sum::<u64>(),
                copied.packets,
                "{ext} {start:?}: ffprobe reads every packet: {counts:?}"
            );
        }
    }
}

#[test]
fn packets_cross_from_ts_into_mp4_and_back() {
    let dir = tempfile::tempdir().expect("scratch");
    for (from, to) in [("ts", "mp4"), ("mp4", "ts")] {
        let source = write(dir.path(), &format!("source.{from}"), &recording(), WriteOptions::default());
        let target = dir.path().join(format!("copy.{to}"));
        let copied = copy(&held(&[&source]), &target, &CopyOptions::default()).expect("copied");
        let (want, got) = (streams(&demux(&source)), streams(&demux(&target)));
        // MP4 hides AAC's priming before 0 with an edit list, MPEG-TS shows it: tick 0 moves, the streams keep their
        // places against each other
        let first = |s: &[(PacketKind, Packets)]| s.first().and_then(|v| v.1.first()).and_then(|p| p.0.start).expect("a video");
        let moved = first(&got) - first(&want);
        for ((kind, want), (_, got)) in want.iter().zip(&got) {
            assert_eq!(got.len(), want.len(), "{from} into {to} {kind:?}: the packets");
            for (i, (g, w)) in got.iter().zip(want).enumerate() {
                // each file's origin is a time of its own time base: a nanosecond rounds either way
                let near = |a: Option<i64>, b: Option<i64>| a.zip(b).is_some_and(|(a, b)| (a - moved - b).abs() <= 1_000);
                let same = near(g.0.start, w.0.start) && near(g.0.decoded, w.0.decoded) && g.0.frame_type == w.0.frame_type;
                assert!(same, "{from} into {to} {kind:?}: packet {i} is {:?}, not {:?}", g.0, w.0);
            }
        }
        assert_eq!(stamps(&target), stamps(&source), "{from} into {to}: the same frames");
        assert_eq!(ffprobe(&target).iter().sum::<u64>(), copied.packets, "{from} into {to}: ffprobe reads it");
    }
}

#[test]
fn a_span_plays_from_its_start_to_its_end() {
    let dir = tempfile::tempdir().expect("scratch");
    let source = write(dir.path(), "source.ts", &recording(), WriteOptions::default());
    let packets = held(&[&source]);
    let options = CopyOptions {
        from: Some(Tick(1_200_000_000)),
        to: Some(Tick(2_500_000_000)),
        streams: CopyStreams::Media,
        start: CopyStart::Zero,
    };
    // frame i shows from i / 30 s: the IDR picture before the span is frame 30, the one on screen at its start 36
    for (ext, first) in [("mp4", 36), ("ts", 30)] {
        let target = dir.path().join(format!("span.{ext}"));
        let copied = copy(&packets, &target, &options).expect("copied");
        let shown = stamps(&target);
        // the file holds the group from its keyframe; MP4's edit list starts it at the frame on screen at the start
        assert_eq!(shown.first(), Some(&first), "{ext}: the first frame shown");
        assert!(
            shown.iter().zip(shown.iter().skip(1)).all(|(a, b)| a + 1 == *b),
            "{ext}: every frame between: {shown:?}"
        );
        // frame 75 starts at the span's end, and the B-frames before it are decoded from it
        assert_eq!(shown.last(), Some(&75), "{ext}: to the last frame before the end, and the reference it needs");
        let (start, end) = (copied.start.expect("a start"), copied.end.expect("an end"));
        assert!(
            start <= Tick(1_200_000_000) && end >= Tick(2_500_000_000),
            "{ext}: the copy covers the span: {copied:?}"
        );
        assert_eq!(ffprobe(&target).iter().sum::<u64>(), copied.packets, "{ext}: ffprobe reads it");
    }
    let out = Command::new("ffprobe")
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .args(["-v", "error", "-show_entries", "format=start_time", "-of", "flat"])
        .arg(dir.path().join("span.mp4"))
        .output()
        .expect("ffprobe missing: it comes with FFmpeg's tools");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let start: f64 = stdout
        .lines()
        .find_map(|l| l.strip_prefix("format.start_time="))
        .map(|v| v.trim_matches('"').parse().expect("a start"))
        .unwrap_or_else(|| panic!("ffprobe gives the file's start: {stdout}"));
    assert!(start.abs() < 0.001, "the MP4 file starts at 0: {start}");
}

/// A sink that keeps the packets in memory in batches: after each, it says so and waits for the go.
struct Batches {
    writer: MemoryWriter,
    size: usize,
    seen: usize,
    ready: Sender<()>,
    go: Receiver<()>,
}

impl PacketSink for Batches {
    fn stream(&mut self, params: &StreamParams) -> Result<(), FfmpegError> {
        self.writer.stream(params)
    }

    fn packet(&mut self, packet: &SourcePacket<'_>) -> Result<(), FfmpegError> {
        self.writer.packet(packet)?;
        self.seen += 1;
        if self.seen.is_multiple_of(self.size) {
            self.ready.send(()).expect("the test listens");
            // the test hangs up once the file is read
            let _gone = self.go.recv();
        }
        Ok(())
    }

    fn finish(&mut self) -> Result<(), FfmpegError> {
        Ok(())
    }
}

/// A memory source that tells each time it waits for more.
struct Waiting {
    inner: MemorySource,
    waited: Sender<()>,
}

impl PacketSource for Waiting {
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
        self.inner.next()
    }

    fn wait(&mut self, max: Duration) -> Result<(), SourceError> {
        // the test may have stopped listening once the source ended
        let _gone = self.waited.send(());
        self.inner.wait(max)
    }

    fn name(&self) -> String {
        self.inner.name()
    }
}

#[test]
fn a_source_still_being_written_is_followed_to_its_end() {
    let dir = tempfile::tempdir().expect("scratch");
    let source = write(dir.path(), "source.mp4", &recording(), WriteOptions::default());
    let target = dir.path().join("followed.mp4");
    let packets = MemoryPackets::new();
    let (ready_tx, ready) = channel();
    let (go, go_rx) = channel();
    let (waited_tx, waited) = channel();
    let batches = Batches {
        writer: packets.writer(),
        size: 40,
        seen: 0,
        ready: ready_tx,
        go: go_rx,
    };
    let feeder = {
        let packets = packets.clone();
        std::thread::spawn(move || {
            let mut batches = batches;
            let pump = Pump::open(&source, PumpOptions::default()).expect("open");
            pump.run(&mut [&mut batches], &mut [], &AtomicBool::new(false)).expect("read");
            packets.end();
        })
    };
    ready.recv().expect("the first batch");
    while packets.streams().len() < 2 {
        go.send(()).expect("the feeder reads on");
        ready.recv().expect("a batch");
    }
    let mut followed = Waiting { inner: packets.source(), waited: waited_tx };
    let copier = {
        let target = target.clone();
        std::thread::spawn(move || PacketMux::copy(&mut followed, &target, &CopyOptions::default(), &AtomicBool::new(false)))
    };
    let mut rounds = 0;
    loop {
        waited.recv().expect("the copy waits for more");
        rounds += 1;
        if go.send(()).is_err() || ready.recv().is_err() {
            break;
        }
    }
    feeder.join().expect("the feeder");
    let copied = copier.join().expect("the copy").expect("copied");
    assert_eq!(copied.packets, packets.len() as u64, "every packet, once the source ended");
    assert!(rounds >= 5, "the copy waited for each batch: {rounds}");
    let source = dir.path().join("source.mp4");
    let (want, got) = (streams(&demux(&source)), streams(&demux(&target)));
    assert!(want == got, "the packets of the whole file");
}

/// The video stream's parameters of the recording at `path`, and its packets' bytes.
fn video_of(path: &Path) -> (StreamParams, Vec<Vec<u8>>) {
    let collect = demux(path);
    let params = collect
        .streams
        .iter()
        .map(|(_, s)| s)
        .find(|s| s.kind == PacketKind::Video)
        .expect("a video")
        .clone();
    let bytes = collect.packets.iter().filter(|p| p.kind == PacketKind::Video).map(|p| p.data.clone()).collect();
    (params, bytes)
}

fn padded(bytes: &[u8]) -> PacketBytes {
    let mut padded = bytes.to_vec();
    padded.resize(bytes.len() + PACKET_PADDING, 0);
    PacketBytes::new(padded).expect("padded")
}

fn held_packet(stream: usize, bytes: &[u8], pts: i64, dts: i64) -> HeldPacket {
    HeldPacket {
        stream,
        bytes: padded(bytes),
        pts: Some(pts),
        dts: Some(dts),
        duration: 0,
        keyframe: false,
        side_data: Vec::new(),
    }
}

#[test]
fn timestamps_going_back_are_refused_naming_the_packet() {
    let dir = tempfile::tempdir().expect("scratch");
    let source = write(dir.path(), "source.mp4", &recording(), WriteOptions::default());
    let (params, bytes) = video_of(&source);
    let frame = |i: usize| bytes.get(i).expect("a packet").as_slice();
    for ext in ["mp4", "ts"] {
        let mut mux = PacketMux::create(&dir.path().join(format!("back.{ext}")), std::slice::from_ref(&params), 0).expect("created");
        let tick = i64::from(params.time_base.den) / 30;
        mux.packet(HeldPacket {
            keyframe: true,
            ..held_packet(params.index, frame(0), 2 * tick, 0)
        })
        .expect("the first");
        mux.packet(held_packet(params.index, frame(1), 5 * tick, tick)).expect("the second");
        let err = mux.packet(held_packet(params.index, frame(2), 3 * tick, tick / 2)).expect_err("dts goes back");
        let FfmpegError::Packets(PacketsError::Timestamps { stream, packet, dts, previous, .. }) = &err else {
            panic!("{ext}: {err}");
        };
        assert_eq!((*stream, *packet, *dts, *previous), (params.index, 2, Some(tick / 2), Some(tick)), "{ext}");
        assert!(err.to_string().contains("packet 2 of stream"), "{ext}: {err}");
        let err = mux.packet(held_packet(params.index, frame(2), tick, 2 * tick)).expect_err("shown before decoded");
        assert!(err.to_string().contains("before its dts"), "{ext}: {err}");
        if ext == "mp4" {
            let err = mux.packet(held_packet(params.index, frame(2), 3 * tick, tick)).expect_err("the same dts");
            assert!(matches!(err, FfmpegError::Packets(PacketsError::Timestamps { .. })), "{ext}: {err}");
        }
        mux.packet(held_packet(params.index, frame(2), 3 * tick, 2 * tick))
            .expect("on after the refused ones");
        mux.finish().expect("finished");
    }
}

#[test]
fn a_change_of_setup_goes_into_ts_and_is_refused_by_mp4() {
    let dir = tempfile::tempdir().expect("scratch");
    // no sound: the second part's would start before the first part's ends, and go back
    let small = Recording { audio: false, ..recording() };
    let large = Recording { width: 640, height: 360, ..small.clone() };
    let a = write(dir.path(), "a.mp4", &small, WriteOptions::default());
    let b = write(dir.path(), "b.mp4", &large, WriteOptions { start: Millis::new(4_000), ..WriteOptions::default() });
    let packets = held(&[&a, &b]);
    let first = demux(&a).packets.len() as u64;

    let err = copy(&packets, &dir.path().join("both.mp4"), &CopyOptions::default()).expect_err("one setup in MP4");
    let FfmpegError::Packets(PacketsError::Changed { packet, .. }) = err else {
        panic!("{err}");
    };
    assert!(packet <= first, "the change before the second part's packets: {packet} of {first}");

    let ts = dir.path().join("both.ts");
    let copied = copy(&packets, &ts, &CopyOptions::default()).expect("MPEG-TS carries the setup in its packets");
    assert_eq!(copied.packets, packets.len() as u64);
    let both = stamps(&ts);
    assert_eq!(both.len(), 240, "every frame of both parts");
    assert_eq!(both.get(..120), Some(stamps(&a).as_slice()), "the first part's frames");
    assert_eq!(both.get(120..), Some(stamps(&b).as_slice()), "the second part's frames");
    assert_eq!(ffprobe(&ts).iter().sum::<u64>(), copied.packets);
}

/// A memory source each of whose packets is counted while FFmpeg holds it.
struct Counting {
    inner: MemorySource,
    live: Arc<AtomicUsize>,
    peak: Arc<AtomicUsize>,
    bytes: Arc<Mutex<usize>>,
}

/// A packet's bytes, counted while they live.
struct Counted {
    bytes: Box<[u8]>,
    live: Arc<AtomicUsize>,
}

impl core::ops::Deref for Counted {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        &self.bytes
    }
}

impl Drop for Counted {
    fn drop(&mut self) {
        self.live.fetch_sub(1, Ordering::SeqCst);
    }
}

impl PacketSource for Counting {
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
        // the copy into an owner of its own happens here, before the measured copy into the file
        let mut padded = Vec::with_capacity(p.bytes.len() + PACKET_PADDING);
        padded.extend_from_slice(&p.bytes);
        padded.resize(p.bytes.len() + PACKET_PADDING, 0);
        *self.bytes.lock().expect("a count") += p.bytes.len();
        let live = self.live.fetch_add(1, Ordering::SeqCst) + 1;
        self.peak.fetch_max(live, Ordering::SeqCst);
        let bytes = PacketBytes::new(Counted { bytes: padded.into_boxed_slice(), live: Arc::clone(&self.live) })?;
        Ok(Next::Packet(HeldPacket { bytes, ..p }))
    }

    fn wait(&mut self, max: Duration) -> Result<(), SourceError> {
        self.inner.wait(max)
    }

    fn name(&self) -> String {
        self.inner.name()
    }
}

#[test]
fn no_packet_bytes_are_copied_on_the_way_to_the_muxer() {
    let dir = tempfile::tempdir().expect("scratch");
    let source = write(dir.path(), "source.mp4", &recording(), WriteOptions::default());
    let packets = held(&[&source]);
    for ext in ["mp4", "ts"] {
        let (live, peak) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
        let bytes = Arc::new(Mutex::new(0));
        let mut counting = Counting {
            inner: packets.source(),
            live: Arc::clone(&live),
            peak: Arc::clone(&peak),
            bytes: Arc::clone(&bytes),
        };
        let target = dir.path().join(format!("counted.{ext}"));
        let (allocations, allocated) = eventfull_testalloc::counts();
        PacketMux::copy(&mut counting, &target, &CopyOptions::default(), &AtomicBool::new(false)).expect("copied");
        let (allocations_after, allocated_after) = eventfull_testalloc::counts();
        let read = *bytes.lock().expect("a count");
        let count = packets.len();
        let (n, b) = (allocations_after - allocations, usize::try_from(allocated_after - allocated).expect("fits"));
        // the source's own copy of each packet (its bytes, padded) is all this side allocates for it
        let own = read + count * PACKET_PADDING;
        assert!(
            b < own + own / 4,
            "{ext}: {b} bytes allocated for {read} bytes of packets: one more copy would double it"
        );
        assert!(n <= u64::try_from(8 * count).expect("fits"), "{ext}: {n} allocations for {count} packets");
        // the muxer's interleaving holds packets by reference until both streams reach them
        assert!(
            peak.load(Ordering::SeqCst) >= 2,
            "{ext}: FFmpeg held {} packets at once",
            peak.load(Ordering::SeqCst)
        );
        assert_eq!(live.load(Ordering::SeqCst), 0, "{ext}: every packet's bytes let go");
    }
}
